# Spec 16 qualification · December 26, 2026

This is a development checkout based on `c743f3fe`. These checks cover part of the [Spec 16 roadmap](specs/16-production-and-agents.md). A passing fixture applies to its stated configuration only.

## Runtime and release checks

| Group | Implemented or exercised | Further qualification |
| --- | --- | --- |
| 16a–c | Three-voter saturation, repeated writes, two tenants with independent claims and scoped readers, pressure eviction and recovery | Sustained saturation, machine-wide resource exhaustion and larger clusters |
| 16d–f | [Release compatibility](release-compatibility.md), leadership transfer, mixed-version Raft, immediate listener reuse, reboot and fenced recovery of encrypted etcd, identity, Secret, two volumes and offline SQLite | Cross-provider snapshots, live multi-writer databases and a wider release matrix |
| 16g–j | Standalone monitors across three server builds, cached image grants, trusted OCI Job with shared Agentgateway, HTTP, MCP, chat, key rotation, cancellation, gateway loss and revocation | External monitors, durable provider budgets and effects after a lost reply, untrusted VM networking |
| 16k–l | Verified OCI staging, authenticated publishing and TLS pull on a clean worker, OpenBao snapshot restore, Kubernetes login, rotation and revocation | Provider replacement and independently held shares |
| 16m | [Rollout checks](rollout-policy.md) for two applications at 30 and 45 seconds beside an uninstrumented application. Verified recovery and failed verification without traffic. | Longer trials and metrics from external gateways |
| 16n–o | Four-node WireGuard relay and fixed hub failover with prefix withdrawal. Private origin update with DNS, HTTP, streaming and unrelated controller status preserved. | Disjoint site prefixes, public tunnels, DNS and live cloud controllers |
| 16p, 16r | Authenticated synthetic push, signed build and review, local Git revert, digest copies in both directions and offline movement of application data | Hosted forge integration, multi-platform signatures and live traffic cutover |
| 16q, 16t | Signed manager handoff at one site, stale command rejection, durable action recovery, standalone to A to B to A to standalone, blocked drain, eviction and healthy replacement. Separate kernel upgrade. | OS provisioning across disconnected sites and coordination across multiple manager stores |
| 16s | [Windows WSL 2 and FreeBSD guest checks](platforms.md) on Fedora | Native workers on either OS remain unqualified |
| 16u | Private preview, regression replay, simulated mail and owner-signed local settings with expiry and drift checks | Protected production review and delivery |

In the [ARM64 core trials](spec16-core.md), the final server used a median 30.80 MiB of leader PSS across 119 pauses, above the proposed 30 MiB ceiling. CPU per write was unchanged to the nearest microsecond. The default compatibility suite passed 132 of 133 cases. [Prometheus cleanup](spec16-core.md#compatibility-and-shutdown) required a separate removal sequence. The Fedora measurements cover the earlier watch history and Raft index changes.

### Native follow-up

[Fedora x86_64](spec16-amd64.md) passed the 15 standard trials, 10 HA tests and 19 rollout tests. Both server builds used the same release inputs with separate native profiles. After three bursts, median idle leader PSS was 42.36 MiB on x86_64 and 35.32 MiB on ARM64. Both exceeded the proposed 30 MiB ceiling. Both used under 1% of a core. The additional twelve-burst and signed handoff tests ran on ARM64 only.

The [ARM64 measurements](spec16-arm64.md) separate the bundled processes from applications, clients, the registry, OpenBao, etcd and Agentgateway. The runtime change is opt-in. The fleet, delivery and approval tools run on demand outside litek8s. The 1,623 passing Rust tests include HA and the two previous rollout schemas. Five existing development probes remain ignored by the default suite. The benchmark and example suites passed 108 Python tests. Earlier results below describe their original builds.

The subsequent memory comparisons on [ARM64](spec16-arm64.md#retained-control-plane-memory) and [Fedora x86_64](spec16-amd64.md#retained-control-plane-memory) tested changes to watch history and the Raft index. The default Rust suite passed 1,626 tests on ARM64, including the three new regression tests. Each architecture reused its existing PGO profile. The release records above still refer to the earlier builds.

#### Repeating a trial

Use [spec16-native.sh](../bench/spec16-native.sh) on Apple silicon with HVF or x86_64 Linux with KVM. The runner checks the server and monitor architectures before boot and rejects emulation. Give each group a new absolute `BENCH_WORK`, an unused output path, and an absolute directory containing the release pair. The script provisions and removes disposable Ubuntu guests matching the host CPU. The `site` group destroys its source VM after verifying the transferred recovery set. No existing host attachment is accepted.

```sh
export PGO_FIXTURE=/absolute/path/to/fixture
export BENCH_WORK=/absolute/path/to/new-work
```

On x86_64, [spec16-fixture.py](../bench/spec16-fixture.py) prepares a new directory with kubectl, the crun and libyajl packages, and the Linux amd64 BusyBox image. The `--services` option includes the four external services and etcdctl. The files are checked against pinned hashes before use. The Ubuntu image must match the SHA-256 pinned in the runner. Set `SPEC16_IMAGE_CACHE` to the directory holding that image.

```sh
python3 bench/spec16-fixture.py amd64 "$PGO_FIXTURE" --services
bench/spec16-native.sh traffic /absolute/path/to/build /absolute/path/to/traffic.json
```

For x86_64 evidence use `python3 bench/spec16-report.py DIRECTORY --target x86_64-unknown-linux-musl`. The analyzer checks the release receipt and cached image digest for that architecture. The default target is ARM64.

On ARM64 the fixture directory contains `kubectl`, `runtime-debs.tar.gz` and `resource-images.tar.gz` with the hashes checked in [pgo-run.sh](../bench/pgo-run.sh). The images include the pinned ARM64 BusyBox manifest. The runtime archive holds crun 1.14.1 and libyajl.

Add `registry` for `pull`, `agentgateway` for `gateway`, `bao` and `registry` for `services`, or `etcd` and `etcdctl` for `site`. The relay trial installs wireguard-tools in disposable guests. `switch` also requires `PREVIOUS_PAIR`. Other groups are `churn`, `paced`, `pressure`, `grants`, `ingress` and `move`. The `churn` and `paced` groups write gzip files. Repeat each with the previous and candidate pairs. Choose distinct `BENCH_LAN_PORT` and `PGO_PORT` values and a new directory per concurrent fixture. Each uses the four SSH ports above its `PGO_PORT` base.

For a longer trial, use `SPEC16_BURSTS=12 bench/spec16-native.sh paced /absolute/path/to/build /absolute/path/to/long.json.gz`. Replay with `python3 bench/spec16-churn.py --paced --bursts 12 /absolute/path/to/long.json.gz`. Each burst sends 4,800 writes over 30 seconds. The next idle window lasts 20 seconds between bursts and 90 seconds at the end. Use 144 bursts for at least two hours of sampled phases. Keep these files separate from the standard three-burst report. Replay checks the requested count and rejects counter resets across cleanup.

Above three bursts the `sample-process` mode uses user and system ticks from `/proc/PID/stat` plus the monitor cgroup counters. It checks the server executable, PID and start time and requires the server to be alone in its group when sampled. If a transient process appears, it waits up to ten 10 ms intervals. Child CPU is excluded. The three-burst trials use service cgroup CPU. Keep their results separate. To include a complete twelve-burst run in the summary, name its output `paced-extended.json.gz`. Partial diagnostic rows stay in the work directory and cannot qualify a run.

#### External adapters and approvals

After the planner and journal steps below, [executor.py](../examples/fleet/executor.py) takes the manager directory, machine ID, operation ID, generation and `--adapter /absolute/path`. The trusted operator adapter receives JSON on stdin containing `state` and `action`. It must recheck current host and cluster authority, fence operations using `state.intent`, and never issue writes on `Inspect`. Return the same `intent` and a `result` of `Observed` with a verified checkpoint `event`, or `Unknown` to keep waiting. Only an inspection with `NotApplied`, `fenced: true`, `online: true` and fresh `confirmedAt` permits another attempt. A timeout never proves absence. The VM example loses the enrollment reply deliberately and queries the live registration. The journal assumes one trusted manager directory per machine.

When several clients share the journal, use `--status` before each action and pass its `revision` with `--expect`. The executor checks the revision under lock before contacting the adapter. If the revision changed, read the phase again and inspect the pending action. Each dispatch increments `dispatch`, even when a retry occurs within the same clock tick. This requires one authoritative journal and separate access controls. Disconnected copies cannot coordinate this way.

```sh
python3 examples/fleet/executor.py "$private_directory" host-7 move-7 43 --status
python3 examples/fleet/executor.py "$private_directory" host-7 move-7 43 \
  --expect "$reviewed_revision" --adapter /absolute/path/to/host-adapter
```

#### Site handoff

[handoff.py](../examples/fleet/handoff.py) keeps one authoritative journal per machine at the site. Two managers can have separate keys and command files. Only the site operator can start a plan or assign and change its owner. Use a private directory, an OpenSSH allowed-signers file named `managers` with a distinct identity and key per manager, and an operator-controlled adapter. Keep these files outside the managers' write access. Transport and operator access controls are external to this example.

After creating the plan, read `--status` as above and use its revision for `--expect`. The site renders a request for one phase. The assigned manager reviews and signs that request on its own machine. Return both files through the authenticated management channel. Only the site runs `deliver`.

```sh
python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 assign \
  fleet-a north primary --expect "$reviewed_revision"
python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 request > command.json

ssh-keygen -Y sign -f "$manager_key" -n litek8s-fleet command.json

python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 deliver \
  command.json command.json.sig --adapter "$host_adapter"
```

The command expires in 120 seconds and binds the fleet, site, machine, operation, generation, phase, owner and revision. To transfer authority, read the latest revision and run `assign` with the next manager's identity. Each assignment increments the ownership epoch, even on a return to the first manager. If a response was lost, the next manager can only inspect the pending action. Changing managers cannot refresh stale inventory. The `handoff` trial repeats `move` with two keys and drops each enrollment reply. This model depends on the site retaining its journal and controlling adapter access. Two isolated copies cannot independently authorize changes.

#### Other approvals

[reviewed.py](../examples/platform/tools/reviewed.py) renders a Git proposal. The operator controls the policy directory, current Deployment, raw webhook key and separate OpenSSH allowed-signers lists for builders and reviewers. Keep these outside the proposed checkout. The verifier checks a SHA-256 HMAC over the original push bytes, repository, branch, commit, target namespace UID, policy version and approval lifetime. The [test](../examples/platform/tools/test_promote.py) constructs the exact inputs, including separate `litek8s-build` and `litek8s-release` signatures.

[layout.py](../examples/maintenance/layout.py) accepts a private directory, issue and new proposal path. It shows the layout-only preview before writing a signature request. The authorized owner signs the exact file with OpenSSH namespace `litek8s-layout`. Supply `--signature` to apply it against the operator's `policy.json`, `owners` list and `settings.json`. The locked update stores the approval receipt and increments the generation. Use the [synthetic example](../examples/maintenance/test_layout.py) to exercise expiry, drift and replay. This grants no deployment or mail permission.

### Live service and worker trials

Run each trial on disposable Linux ARM64 guests with the [small-host settings](../CONTRIBUTING.md#small-host-fixture). The [native results](../bench/results/2026-12-26-native-pgo/README.md) use the same source inputs for both server profiles. All credentials, services, Pods and data are local to the fixtures.

- **Shared gateway.** [shared-gateway.py](../bench/node/shared-gateway.py) starts a trusted OCI Job and Agentgateway 1.8.1. The Pod's projected token must match the configured audience, ServiceAccount and Pod UID. The Job can access a synthetic inventory API, chat model and approved MCP tool. A different identity and a disabled tool fail. NetworkPolicy blocks direct upstream access and then denies new gateway connections while the same Pod and listener remain live. This tests network revocation. The signed attempt record, upstream billing and established sessions need independent checks.
- **Secrets.** [platform-services.py](../bench/node/platform-services.py) creates a private OpenBao 2.7.4 store, snapshots it, writes a different value, restores and verifies the original value. After a restart it requires two shares and verifies Kubernetes login, read-only scope, rotation, revocation and ServiceAccount deletion. A single test process holds all shares.
- **Registry.** Distribution 3.1.5 requires bcrypt-backed authentication on both loopback registries. Anonymous access and an incorrect password fail. Two distinct ARM64 images travel in opposite directions through verified OCI layouts. The trial checks the manifest and blobs, restarts the first registry with new credentials and verifies both manifests. The [cold worker](../bench/node/cold-pull.py) starts with a private CA and an empty runtime cache. Its anonymous request fails. A Pod with an image pull Secret starts over TLS and the worker caches the published digest.
- **Worker move.** Run the `move` group to include a fourth guest for replacement capacity. [spec16-worker-move.py](../bench/spec16-worker-move.py) uses separate credentials for cluster assessment and host actions. A disruption budget blocks the first drain. After its removal, the manager acknowledges the source's capacity warning, cordons the worker, evicts through the API and waits for a new Ready Pod. Each removal quarantines old agent state, checks both clusters and verifies HTTP 403 on reuse of the old credentials. The worker ends standalone. The trial recovered three enrollments with lost replies and rejected 15 delayed commands with stale journal revisions. The [reboot trial](#worker-reboot) also tests eviction during maintenance.
- **Standalone maintenance.** A [separate host trial](../bench/spec16-standalone-update.py) upgraded the Ubuntu 24.04 ARM64 kernel from `6.8.0-147-generic` to `6.8.0-163-generic` without a cluster, kubeconfig or running litek8s process. It used the signed Ubuntu package index and downloaded packages before the install. The [record](../bench/results/2026-12-26-native-pgo/arm64/standalone.json) shows 12.1 s for installation and 17.8 s for reboot and verification. The machine ID was unchanged, the boot ID changed and the installed and running kernels matched. Replaying the result left exactly one journal event. Use a fresh `os16` guest with the original kernel and updated apt indexes. Run `python3 bench/spec16-standalone-update.py --disposable-vm OUTPUT` only during an approved test window. It installs the pinned version and reboots the guest. The package must still be available in the guest cache or repository. This covers a kernel update within one OS release.

### Recovery

**External storage.** The [encrypted etcd drill](../bench/results/2026-12-26-native-pgo/arm64/etcd.txt) used etcd 3.6.5 with mutual TLS and the native macOS ARM64 debug server. It passed four 200-write watch series, snapshot restore with separately held keys, missing and incorrect key rejection, verification of 79 imported objects, all three rewrite tests and writer failover between two API frontends.

On a separate Linux ARM64 guest, the [CSI drill](../bench/results/2026-12-26-native-pgo/arm64/csi.txt) restored a hostpath snapshot after deleting the source volume. It verified an 8 KiB payload, protection during a pending restore, controller restart and both Retain and Delete policies. The [samples](../bench/results/2026-12-26-native-pgo/arm64/csi.jsonl) recorded 21.81 MiB PSS before setup and 32.93 MiB at the end with the driver still installed and five litek8s monitors. The server consumed 2.65 CPU seconds over 193.46 s. External processes are excluded. This covers one host. The [two-host drill](spec16-arm64.md) covers a logical etcd export with a local volume. Cross-provider recovery remains open.

Run `bench/release-compatibility/run.sh` in a checkout with the pinned release commit. Check `dev/cargo test --locked --test ha -- --nocapture` for worker panics as well as errors. On shutdown, the server closes the proposal gate, stops Raft and joins both the leader and lease-renewal tasks before tearing down the runtime. A pending synchronous lease write could otherwise return after Tokio had stopped its timers. The compatibility drill rejects worker panics even when all assertions pass. Cancelling a concurrent handoff leaves the gate closed. The watchdog accepts a normal Raft stop only on explicit shutdown. The handoff waits up to two seconds for every follower to confirm the barrier before stopping heartbeats. It rechecks the term, leadership, log position and replication. With one voter stopped, the negative test expects a refusal and a successful subsequent quorum write.

The offline drill consumes an independently archived SQLite ledger. It validates seven acknowledged writes and the same object UIDs on each restored member. New writes remain possible. A separate, disposable [volume trial](../bench/node/volume-recovery.py) writes random content through a BusyBox Pod on a local PVC, serves it over HTTP, replaces the server, checks the original container and monitor, then stops the writer. It moves the original data and WAL aside, restores the recovery set and requires a fresh Pod with the original claim to serve identical bytes. The source is quarantined inside the guest. This checks the restore procedure on one host.

**What passed.** The ARM64 default suite passed 1,621 tests with five pre-existing ignores. The 0.2.28 client connected, WAL upgrade and rollback passed, and an older voter caught up after replacement while the other two continued to accept writes. Ten consecutive ARM64 recovery runs passed after the follower catch-up fix. The final ARM64 restore also recovered all seven records in each mode. The whole WAL and three-voter drills used 0.31 and 1.10 litek8s CPU seconds respectively. Earlier x86_64 runs used 0.92 and 2.97 seconds. These include startup, verification, negative cases and teardown of debug builds. They exclude the Python fixture and its application.

Four captured planned transfers per architecture lost no acknowledged writes. ARM64 had one failed request and a longest write gap of 1.54 s. The archived Fedora series, before the final shutdown and retry changes, had two failed requests and a maximum gap of 1.185 s. Treat a failed request as an uncertain outcome and reconcile before retrying.

**Partition cost.** The Raft metrics receiver could report the same update on each retry. Reads that fail a quorum check and writes waiting for a leader now wait for a different leader, termination or a 200 ms timeout. On ARM64, two four-second network cuts produced 67,642 and 80,671 log lines containing `timeout while confirming leadership` between the partition and heal markers. Five cuts over three runs after the change produced 68, 39, 85, 53 and 85 such lines. The linearizability checks passed. These counts measure failed checks logged during the fault. They do not measure total client errors or CPU time. To repeat, run `dev/cargo test --locked --test ha linearizable_under_leader_kills_and_partitions -- --nocapture` and count only complete partition windows.

**Fedora 45 repeat.** Both shutdown and retry regressions passed. The two partition counts fell from 286 and 403 to 41 and 59. The first run after the retry fix passed 9 of 10 HA tests. A restarted server could not rebind its loopback port within 20 s. That port had 1,095 sockets in TIME_WAIT after exit. An unchanged rerun passed all 10 tests, including the linearizability check. The transfer had one failed request, zero lost acknowledged writes and a maximum gap of 1.175 s. The intermittent bind failure remains unresolved.

### Worker reboot

Use a fresh [bundled three-node fixture](../bench/spec12-cluster.sh) with one server and two agents. Run [the worker trial](../bench/spec16-worker-reboot.sh) once before tearing the fixture down. Set `LITEK8S_LOCAL` to the checkout CLI and `REBOOT_IMAGE` to a pinned BusyBox digest available to both workers. The trial checks the fixture and cluster UID, aliases the existing test binary and systemd unit to their installed names and supplies the management metadata normally written by `cluster apply`. It reboots only the local QEMU guest `lk2`.

With one replica on the target worker, the upgrade command first paused for lack of eligible capacity. After a second worker became eligible, the Eviction API returned HTTP 429 to protect the last replica. A competing sequence was refused. Scaling to two replicas allowed the same plan to drain. Both replacements were Ready on the other worker. The host manager requested one reboot. The original Node returned with a new boot ID and the CLI restored scheduling. Repeating the completed command returned the same record. This tests a reboot on the same OS and release.

In the repeat with the experimental ARM64 blend, all four checks while waiting for the reboot passed. Each checked readiness of both replacement Pods and an HTTP read inside one of them. An older sequence was refused after completion. Run the [guest sampler](../bench/node/spec16-sample.py) as root on each fixture node five seconds before starting the trial. Restart it on the rebooted worker after the trial and allow 16 seconds before teardown. To preload images, use the same [fixture patch](../bench/results/2026-12-26-spec16/isolation.patch) as for isolation. The samples exclude the operator CLI, time offline and the first seconds after boot.

| ARM64 guest | One-second samples | Highest combined PSS (MiB) | Observed CPU seconds |
| --- | ---: | ---: | ---: |
| Server | 46 | 35.50 | 0.18 |
| Drained worker before reboot | 17 | 22.71 | 0.04 |
| Worker receiving the replicas | 48 | 23.51 | 0.10 |
| Rejoined worker | 18 | 19.45 | 0.02 |

### Resource measurements

Only litek8s processes are counted. PSS is proportional set size. The server includes the embedded worker. Each resident crun monitor is counted once. Workloads, crun itself, Agentgateway, registries, secrets providers, Python, kubectl, the guest OS and the VM host are excluded. Median PSS is the median of the simultaneous sums. CPU uses process ticks over elapsed monotonic time and is expressed as a percentage of one core. A zero means no tick was observed. These are short single trials with a 10 ms CPU tick, so CPU differences of a few ticks are inconclusive.

| Trial | Window | Server MiB | Monitors MiB | Combined MiB | CPU |
| --- | --- | ---: | ---: | ---: | ---: |
| ARM64 control | Empty, 15 s | 19.76 | 0 | 19.76 | 0.00% |
| ARM64 candidate | Empty, 15 s | 21.37 | 0 | 21.37 | 0.00% |
| ARM64 control | One idle Pod, 15 s | 20.63 | 0.56 | 21.20 | 0.07% |
| ARM64 candidate | One idle Pod, 15 s | 23.08 | 0.57 | 23.65 | 0.00% |
| ARM64 control | 120 requests, 24 s | 21.12 | 0.31 | 21.43 | 0.08% |
| ARM64 candidate | 120 requests, 24 s | 23.97 | 0.31 | 24.28 | 0.17% |
| ARM64 candidate | Two Pods before observation, 15 s | 24.18 | 0.62 | 24.80 | 0.13% |
| ARM64 candidate | Observing, 49 s | 28.84 | 0.62 | 29.46 | 0.06% |
| ARM64 candidate | Completed, 15 s | 28.91 | 0.62 | 29.53 | 0.07% |
| x86_64 rollout build | Two Pods before observation, 15 s | 41.11 | 0.78 | 41.89 | 0.13% |
| x86_64 rollout build | Observing, 49 s | 42.21 | 0.78 | 43.00 | 0.16% |
| x86_64 rollout build | Completed, 15 s | 42.23 | 0.78 | 43.01 | 0.13% |

**Main finding.** The ARM64 one-Pod idle increase of 2,512 KiB comprised 2,536 KiB more file-backed PSS and 24 KiB less anonymous PSS. During the first rollout window the combined median increased by 4,772 KiB, including 4,536 KiB file-backed. PSS stayed elevated for the next 15 seconds despite unchanged terminal policy status. This does not establish a permanent allocation or a leak. The server exceeds the 20 MiB target. The x86_64 server exceeds the proposed 30 MiB ceiling even before observation. Reprofile the final binaries and repeat on each architecture before setting a release budget.

**Rollouts.** Two Ready Deployments named `web` served synthetic counters. The default 30-second check failed on 60 of 300 requests. The independently configured 45-second check passed with zero failures in 440 requests on ARM64 and 450 on x86_64. Only two reads per Pod were needed. The measurement includes policy creation, controller work and status writes.

**Fleet.** Following the ARM64 rollout, 200 consecutive authenticated previews took 169 ms. The 100 current requests were accepted and the 100 stale requests refused. The server and monitors used four CPU ticks (40 ms) in that burst and reached 29.88 MiB combined. There was no change in membership.

**Trusted Jobs.** Separate ARM64 guests sampled the server and transient monitor every 10 ms from server start through cleanup. The observed maximum was 33.57 MiB without a route and 35.04 MiB with the guard and token projection. Both used 0.24 server CPU seconds. No monitor ticks were observed. The short-lived litek8s clients used 0.71 and 0.70 CPU seconds respectively, measured separately. Their PSS and any monitor activity between samples are outside these maxima. No provider call was made. In the volume trial, restore through the first successful HTTP read took 0.44 s.

**Scope.** ARM64 used Linux guests on Apple silicon with one vCPU, 512 MiB and two 8 GiB disks. The build reproduced the December 16 control hashes using the pinned musl toolchain and existing PGO input. The local candidate included the runtime changes before the final HA shutdown, handoff and retry corrections. Fedora used a separate x86_64 rollout build before the fleet, agent and routing changes and the corresponding BusyBox platform digest. Compare only matched phases within a build or the two ARM64 baseline trials. The offline operator tools add no resident litek8s process. Per-request routing cost and sustained fleet load still need measurement. The subsequent native trials include the HA corrections and combined six-node footprint.

Recompute the [summary](../bench/results/2026-12-26-spec16/summary.json) from the [saved samples](../bench/results/2026-12-26-spec16/samples.json.gz) with [summarize.py](../bench/results/2026-12-26-spec16/summarize.py).

Use the [small-host fixture](../CONTRIBUTING.md#small-host-fixture) and [resource runner](../bench/resource-trial.py) with a verified binary, the corresponding sibling monitor, `BENCH_EXPECTED_SHIM_SHA256` and a preseeded image cache. Run one disposable guest per command. The previous pair is an independently verified directory containing both executables. Development comparisons use the [local comparison harness](../bench/results/2026-12-26-spec16/harness.patch), with the same checksum checks. They do not confer release approval.

```sh
BENCH_RESOURCE_TRIAL=1 BENCH_ROLLOUT_HEALTH=1 BENCH_FLEET_PREVIEW=1 bench/run.sh kube-crun
BENCH_RESOURCE_TRIAL=1 BENCH_VOLUME_RECOVERY=1 BENCH_UPGRADE_FROM="$previous" \
  BENCH_PREVIOUS_BINARY_SHA256="$old_sha" BENCH_PREVIOUS_SHIM_SHA256="$old_shim_sha" bench/run.sh kube-crun
```

### ARM64 profile-guided optimization

The final source was cross-compiled on this Mac for Linux ARM64 musl with Rust 1.100.1, LLVM 23.1.5 and Zig 0.15.2 for C dependencies. This is a separate comparison from the native Alpine builds above. The checkout profile was trained with native Linux builds. Applying it to a different build environment can change symbol matching. Do not use the cross-compiled baseline to estimate savings on a native release.

Two new profiles used only the instrumented server process. One VM exercised the single-node workload and another exercised the two applications and 200 fleet previews. The rollout verdict function recorded counts only in the second workload. After normalizing total counts, the fresh profile gives the two workloads weights of 3 to 1. The blend uses the previous multi-role profile, single-node training and rollout training with weights of 6, 3 and 1. Those are experimental choices. Rebuilding the [profiles](../bench/results/2026-12-26-spec16/profiles.py) reproduced both hashes. The compiler reported 2,239 control-flow hash mismatches in each new build. LLVM can discard affected counters. The same unprofiled monitor ran in all cases.

Values are MiB. The first row measures disk size. For empty, idle, traffic and rollout phases, each cell averages two independent trial medians of combined PSS. Pressure uses one trial. Job peaks use one start through cleanup. A dash means unmeasured. Each command ran in a separate small guest. Some guests ran concurrently on the same 16-core host after compilation. The training guests are excluded.

| Phase | Existing profile | Fresh | Blend |
| --- | ---: | ---: | ---: |
| Server executable size | 52.06 | 43.84 | 43.51 |
| Empty | 31.18 | 16.08 | 15.52 |
| One idle Pod | 34.84 | 17.69 | 17.17 |
| 120 requests | 35.36 | 18.00 | 17.40 |
| Two Pods before observation | 35.62 | 17.97 | 17.69 |
| Observing rollout | 36.29 | 18.36 | 18.17 |
| After observation | 36.37 | 18.42 | 18.23 |
| Injected pressure | 40.54 | 32.68 | 32.60 |
| Signed Job peak | 41.57 | — | 32.28 |
| Restricted Job peak | 41.27 | — | 33.68 |

With one idle Pod the existing profile and blend each used four CPU ticks across 30 s. During observation both used 14 ticks across 98 s. Fresh training used three and eleven ticks respectively. Each tick is 10 ms. These small differences cannot establish CPU savings. Each signed Job used 0.27 server CPU seconds with the existing profile and 0.23 with the blend. The litek8s clients used 0.79 and 0.78 seconds with the existing profile and 0.68 each with the blend. There were no upstream calls.

**Pressure and isolation.** All three builds passed [the pressure drill](../bench/node-pressure-e2e.sh) with Ready and unavailable signals, eviction, Lease renewal, blocked placement and stabilized recovery. Across 119–120 seconds the sampled server used 15, 10 and 11 CPU ticks respectively. No monitor was resident in those samples. Pressure and active HA remain important memory risks.

The [isolation fixture](../bench/spec16-isolation.sh) used [the pinned image and preloaded runtime packages](../bench/results/2026-12-26-spec16/isolation.patch). With the existing profile, one server and two agents passed cross-node checks, offline WAL restore, rejection without policy enforcement and a same-node repeat. The blend passed with three Raft voters. Credentials kept their namespace scope after the leader changed. Both fixtures verified network approval, revocation and namespace reuse. One-second samples covered parts of the tests. The highest observed per-node total was 45.04 MiB on the standalone server and 41.27 MiB on a voter. These are different topologies. Process ticks omit work before the first or after the last sample of a process.

To repeat, use a separate build directory per variant, rust-lld and the same uninstrumented monitor. Enable local comparison with the harness patch. Run the normal workload and the rollout workload with fleet previews on separate guests. Set `BENCH_TRAIN_PROFILES` to a fresh directory for each one. Extract only the verified main PID's `.profraw` and run `llvm-profdata merge` separately on each. Set `out` to a new directory for the combination. Clear the training settings before measuring. Between the two builds, set `single` and `rollout` to the two indexed profile paths.

```sh
target=aarch64-unknown-linux-musl
export LITEK8S_RELEASE=1 LITEK8S_SHIM_PROFILE=off CARGO_PROFILE_RELEASE_STRIP=symbols
RUSTFLAGS=-Cprofile-generate=/tmp/lk-prof dev/cargo rustc --locked --release \
  --target "$target" --bin litek8s -- --cfg litek8s_pgo_training
python3 bench/results/2026-12-26-spec16/profiles.py "$LLVM_PROFDATA" \
  "pgo/$target.profdata" "$single" "$rollout" "$out"
LITEK8S_PGO_PROFILE="$out/blend.profdata" dev/cargo build --locked --release \
  --target "$target" --bin litek8s
```

**Release decision.** Keep these two experimental profiles outside the release defaults. The [native qualification](../bench/results/2026-12-26-native-pgo/README.md) uses separate training by target and optimization level. The [release PGO guide](../bench/PGO.md) describes those checks.

### Native results with the HA fixes

The [final comparison](../bench/results/2026-12-26-native-pgo/arm64/final/paired.md) isolates the lease shutdown fix. Idle PSS changed by less than 0.15 MiB per role. The leader settled at 28.74 MiB. The corrected server passed 2,125 normal probes with two errors in 298 probes during leader loss and rejoin. Median follower LIST p99 rose from 2.45 to 4.63 ms. A [longer check](../bench/results/2026-12-26-native-pgo/arm64/README.md#longer-follower-check) with 1,500 paced requests per trial found overlapping ranges of 5.26–5.59 ms before and 5.10–5.41 ms after the fix. All 2,688 additional Service probes passed. The compiler experiment below preceded the lease fix.

The [ARM64 trials](../bench/results/2026-12-26-native-pgo/arm64/README.md) held the source constant and compared the December 16 profile, fresh level 3 and freshly trained `s`. Median six-node PSS under traffic was 147.94, 138.59 and 124.08 MiB respectively. This includes six main processes and six monitors. Median total CPU was 1.54%, 1.71% and 1.71% of one core. The ranges overlapped. See the CPU per LIST results for busier workloads.

On [Fedora x86_64](../bench/results/2026-12-26-native-pgo/amd64/README.md), training specifically for `s` reduced server bytes by 14.13% against freshly trained level 3. Deployment CPU increased by 3.2–26.7% depending on the role. Both targets retain level 3. Three Fedora leader loss trials after the shutdown fix measured median idle leader PSS of 35.77 MiB and median recovery to the first write of 5.57 s. Six of 399 probes failed during loss and rejoin. All 589 ordinary probes passed. Every acknowledged write survived and watches resumed.

Reusing level 3 training at `s` left only one common function out of 166,476 and no positive counts in either LLVM probe. Retrain when changing the level. All three builds with matching training levels recovered seven acknowledged writes in both WAL and Raft. In the local-volume test, the container and monitor survived the change of binary and a fresh Pod served the restored data in 0.45 s.

## Fleet operator workflow

An independent manager uses [the preview client](../examples/fleet/planner.py) with one trusted kubeconfig and explicit mappings. Bind `create` on `nodeassessments` in API group `fleet.litek8s.dev` only to authorized managers. The request to `POST /apis/fleet.litek8s.dev/v1alpha1/nodeassessments` has a 4 KiB limit and follows normal HA forwarding. Identify each cluster by its `kube-system` namespace UID. Bind a worker using Node annotations `cluster.litek8s.dev/role=agent` and `fleet.litek8s.dev/machine-id`. Protect those bindings from unauthorized changes. A preview does not grant permission to drain or enroll.

The optional [Fleet adapter](../examples/fleet/fleetdm.py) makes one [Get host](https://fleetdm.com/docs/api/rest-api#get-host) request per invocation. Configure an independently verified binding in the trusted record, for example `"fleet":{"origin":"https://fleet.example.org","hostId":7,"uuid":"5a96ea7b-d742-4edb-91ff-6b1daf1c57ce","fleetId":null}`. Supply an explicit fleet ID for an assigned host. Use a read-only API token on standard input. Only use the output if the command succeeds.

```sh
python3 examples/fleet/fleetdm.py inventory.json --origin https://fleet.example.org < "$token_file" > machine.json
```

The adapter checks the numeric ID, UUID and fleet assignment. It preserves membership, records the OS and CPU details with their own update time and uses the earlier of the verified inventory time and Fleet's last contact. A fresh heartbeat cannot make outdated membership current. A disconnected host, unknown assignment or identity change blocks the plan. Tests use a local HTTPS server with synthetic responses. No live Fleet deployment or fleet-wide write API is qualified.

Supply a dated machine record from a trusted inventory. The following example requires a fresh Unix timestamp and real UIDs. For an unattached host use `"membership":"standalone"`. An OS upgrade also needs `bootId` and `desiredOS`.

```json
{"machineId":"host-7","nodeName":"worker-7","confirmedAt":0,"online":true,"revision":14,
 "membership":{"clusterId":"cluster-a-uid","nodeUid":"node-uid"}}
```

```sh
python3 examples/fleet/planner.py machine.json move-7 43 cluster-b-uid \
  --kubeconfig "$config" --cluster cluster-a-uid=site-a --cluster cluster-b-uid=site-b > plan.json
python3 examples/fleet/checkpoint.py "$private_directory" plan.json --inventory machine.json
python3 examples/fleet/checkpoint.py "$private_directory" observation.json
```

For a move, the manager asks the destination first. It stops on stale inventory, mismatched replies, unknown membership, outages or a conflicting operation. Only a matching warning ID can acknowledge reduced capacity. A storage or disruption blocker still wins. After acceptance, the [journal](../examples/fleet/checkpoint.py) serializes changes on a single manager and rejects old or conflicting observations. Supply independently verified host and cluster evidence as shown in the [tests](../examples/fleet/test_checkpoint.py). Each adapter retains its own credentials. The journal records progress and never issues a machine command. It cannot arbitrate writes from managers using different state directories.

The journal archives each completed generation in a separate file before starting the next one. It requires newer inventory matching the last confirmed membership and Node UID, plus the boot ID after maintenance. Use a private local directory with file locks and hard links. Set a retention policy for the archived records. The simulated observations covered standalone upgrade, joining A, maintenance, moving to B, leaving and rejoining A.

The [CLI drill](../bench/release-compatibility/fleet.py) starts a three-voter source and a separate destination. The manager queries a follower at the source with a synthetic Node. The leader's capacity warning pauses the plan until acknowledged. When the destination refuses a name conflict, the source Node stays schedulable. The drill requires kubectl and uses only temporary contexts.

```sh
dev/cargo build --locked --bin litek8s
python3 bench/release-compatibility/fleet.py target/debug/litek8s
```

## Optional operator tools

These commands run on demand outside litek8s. Use trusted local inputs. No controller, agent or external account is required to run their tests.

- [Bundle preflight](../examples/platform/tools/bundle.py) accepts a version 1 lock with a `packages` map. Each entry specifies `owner` and `version`. A `local` entry includes `requires` and `manifests` with independently approved single-platform OCI manifest digests. An `external` owner adds only a readiness prerequisite. Check the total unique blob bytes before using `--stage` with a fresh directory. Verify signatures separately. Layers are copied as opaque bytes.
- [Ingress rendering](../examples/platform/tools/tunnel.py) takes a hostname map with `namespace` and `ingressUid`, a complete Kubernetes resource list and an output path. Only the `litek8s-tunnel` class, plain HTTP, Exact or Prefix paths and internal selector-backed ClusterIP Services qualify. Provide complete authorized snapshots. A missing route in the input removes it. An invalid claim leaves the prior file unchanged.
- [Promotion](../examples/platform/tools/promote.py) consumes a Git-held Deployment in JSON, target, verified build record, separate approval and new output path. A trusted publisher must authenticate the records. It checks the prior file hash, artifact scope, rollout and expiry before rendering. The Git owner reviews and commits. The [test](../examples/platform/tools/test_promote.py) uses a temporary repository.
- [Preview](../examples/maintenance/preview.py) reproduces a month-end issue with synthetic data. It separates the report defect and running-total setting and simulates delivery. A private temporary directory expires after 900 seconds by default.

```sh
python3 -m unittest discover -s examples/platform/tools
python3 -m unittest discover -s examples/fleet
python3 -m unittest discover -s examples/maintenance
python3 examples/maintenance/preview.py examples/maintenance/issue.json --seconds 60
```
