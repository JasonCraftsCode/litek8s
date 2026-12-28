# Spec 18 · Event-driven reconciliation and default plugin support

**Implementation in progress** · [Capacity benchmarks](16a-capacity-benchmarks.md) · [Small-host fixture](../../CONTRIBUTING.md#small-host-fixture)

A quiet cluster should do little work when nothing changes. A newly installed driver should become usable promptly, even if no Pod has requested it yet. Measure both properties and prove that missed notifications cannot strand a workload.

The baseline requires explicit enable flags. The existing `resource.k8s.io/v1` API is already served without `--enable-dra`. The timer inventory comes from `test/kubernetes-nonconformance-137` at `5797d07d`, checked against `main` at `6524ecf1`. The intervals below describe code paths. The targets are proposals. [Focused Fedora results](#fedora-quiet-workload-results) cover the four follow-up changes.

**Outcome.** New installations turn on DRA, CSI and device plugin support by default wherever supported. Omitting the three flags on an eligible node has the same effect as passing `--enable-dra --enable-csi --enable-device-plugins`. A user can deploy a compatible plugin later without restarting litek8s. Installing drivers, switching the default StorageClass and changing the container runtime remain separate operator choices. Keep the current wire protocols and workload journals.

## Defaults and compatibility

| Role | With no integration flags | Explicit selection |
| --- | --- | --- |
| New API server, including `--no-node` | Enable the CSI and DRA control planes. A server without a node opens no plugin sockets | `--disable-csi` or `--disable-dra` switches off that integration across the server and its local node |
| Eligible embedded or standalone agent | Enable CSI and DRA on participating nodes and start the device plugin listener | On a standalone agent, `--disable-dra` and `--disable-csi` opt that node out. `--disable-device-plugins` is always node-local |
| Ineligible or shared host | Leave affected node integrations inactive and give the precise reason. Preserve server APIs and ordinary workloads | Fail an explicit enable request with an actionable error. Reject node-only options with `--no-node` |

Keep bare enable flags as explicit requirements. The disable flags are new. Reject contradictory choices before any side effects. Resolve omitted, required and disabled modes in one place for [CLI](../../src/cli.rs), [installation](../../src/install.rs), cluster arguments and [dev clusters](../../src/dev/mod.rs). Resolve the actual runtime before applying [host checks](../../src/kube/agent/mod.rs). Treat `--device-plugin-dir` and `--device-plugin-resource` as explicit device plugin requests, validate them and reject them with an opt-out. Test all eight combinations and both runtime choices.

**Eligibility.** Use privileged Linux with cgroup v2, crun or configured CRI, and private kubelet paths. Keep Docker, rootless nodes and the macOS host free of implicit node integrations. Evaluate an isolated Linux guest inside the guest. Require CDI support for DRA device delivery and for plugin responses that use CDI. Keep bundled CDI ownership and explicit resource overrides. Never infer support from the presence of hardware, a Helm chart or an installed plugin.

**Socket ownership.** Before probing drivers or mutating paths, check directory ownership, permissions, symlinks, live kubelet sockets and competing agents. Establish exclusive ownership with a lock and durable node identity for directories created by litek8s. Treat an ambiguous existing registry as shared. A lock alone cannot exclude a kubelet. Never unlink foreign endpoints. Restrict restart cleanup to verified, dedicated directories and recheck socket identity immediately before removal. Test two agents, a foreign listener, a replaced endpoint and stale owned sockets. Keep the same-UID check and private permissions on [the registration listener](../../src/kube/agent/device_plugin/registration.rs).

### What should run on each node

- **No plugins installed.** Start one shared registry watch and listen on `/var/lib/kubelet/device-plugins/kubelet.sock`. Expect no plugin capacity or driver RPCs on a fresh node with empty directories. Ordinary Pods bypass the allocation lock. Keep local-path as the default StorageClass.
- **A device plugin registers.** Let the [device manager](../../src/kube/agent/device_plugin/mod.rs) start `ListAndWatch` even without consumers. Report changes and resend inventory on reconnect. Preserve disconnect handling, the grace period and saved allocations. Start no discovery timer for this protocol.
- **A workload requests a resource.** Call `Allocate` only for matching device requests. Preserve the supported [DRA](../dra.md) API versions, scheduling, claim preparation and cleanup. Enabling DRA adds no new driver protocol. Verify a missing driver cannot let a Pod start without a required device or mount. Test ordinary Pods alongside an unresponsive plugin.

### Upgrade and rollback

Record a versioned default policy at initial cluster and node creation. Existing unversioned installations retain opt-in behavior until explicitly migrated. For an existing cluster, first upgrade binaries with the previous settings, then enable CSI and DRA consistently on servers and activate participating nodes with explicit flags. Record the new policy only after checking the whole cluster. Honor prior explicit flags and inherit cluster settings on join.

Preserve the [multi-server etcd identity](../../src/kube/etcd/multi.rs), including legacy missing DRA fields. Reject mismatched server settings before writing. Keep an incompatible stored identity on the previous policy until a compatible migration exists. Check old/new server-agent combinations through the [capability handshake](../../src/kube/agent/hub.rs). Keep `enableCsi` and `enableDra` on `/litek8s/v1/integrations` as server settings. Expose effective node capabilities and reasons for inactivity separately from registered driver counts.

Never silently downgrade when stored state requires an integration. Preserve server disable checks, `csi-mounts.json`, `dra-claims.json` and `device-plugin-allocations.json`. Test restart with live resources, refusal to disable, successful drain and opt-out, then rollback with the previous binary's explicit flags. Update CLI help, [integration](../kubernetes-integrations.md), [device](../gpus.md) and DRA guides, service examples and fixture expectations with the implementation in both languages.

## Remaining timers and scope

| Area | Before Spec 18 | Current trigger and scope |
| --- | --- | --- |
| [API aggregation](../../src/kube/aggregator.rs) | Each server lists APIServices, then sleeps 2 s with no delegated APIs or 1 s otherwise | Registration changes. Only delegated backends get a 1 s health check per backend. |
| [API watches](../../src/kube/server.rs) | Each stream ticks every 5 s without bookmarks or 30 s with them | Data, disconnect or expiry. Only guarded or scoped streams without bookmarks have a 5 s check. Bookmark streams tick every 30 s. |
| [DRA](../../src/kube/agent/dra/mod.rs) and [CSI](../../src/kube/agent/csi/mod.rs) | Enabled agents scan the same registry every 3 s and 5 s respectively. DRA caches socket identities. CSI repeats registration RPCs | One [registry watch](../../src/kube/agent/csi/registry.rs) per participating node, with a 5 min safety scan or 3 s polling without notifications. No DRA health timer. CSI details below. |
| [Authentication](../../src/kube/authentication_config.rs) | With `--authentication-config`, read the file every 5 s | File changes, with a 30 s metadata check on directly watched local files and 5 s otherwise. Only with the flag. |
| [Log followers](../../src/kube/agent/crun/log_reader.rs) | [Docker](../../src/docker/engine.rs) waits 100 ms, [crun](../../src/kube/agent/crun/mod.rs) and [CRI](../../src/kube/agent/cri/logs.rs) 250 ms at EOF. [Live queries](../../src/kube/agent/obs.rs) poll every 500 ms | Only active readers. File and exit events plus a 5 s check, 10 s for live queries, 1 s for untracked CRI status. The shorter polling intervals return if notifications fail. |
| [CRI exits](../../src/kube/agent/cri.rs) | List containers and sandboxes every 3 s and on relevant runtime events | Runtime events and [Linux process descriptors](../../src/kube/agent/cri/exits.rs). One audit every 30 s with full coverage or 3 s otherwise. No periodic exit lists with no pending attempts. |
| [HPA](../../src/kube/controllers/hpa/mod.rs) | Requeue every 250 ms while asynchronous work is pending | Task completion, retries and the 15 s metrics cycle per active autoscaler. |
| [Event retention](../../src/kube/controllers/misc.rs) | The API server scans core Events every 60 s. The controller scans both API groups every 300 s | One expiration deadline per logical Event, normally 1 h after its last timestamp. No periodic whole-store scan. |
| [HA endpoints](../../src/kube/server.rs) | Leader lists server Leases every 5 s | HA leader only. Lease changes, endpoint changes and expiry, with a 30 s clock recovery bound. Each HA server renews its Lease every 10 s. |
| [Terminal UI](../../src/ui/kube/watches.rs) | Home lists Nodes every 30 s | A Node watch for the connected UI context. A 30 s list fallback covers list-only permission or missing resource versions. |
| [Device plugins](../../src/kube/agent/device_plugin/registration.rs) | Registration socket | No discovery timer. A registered plugin streams changes even with no consumers. A disconnect starts a one-time 5 min grace period. |

On a healthy node with no plugins, the only recurring discovery work is the shared registry safety scan. With a compatible server, empty CSI inventory goes out at connection, reconnect and change. Older servers retain a 30 s report. Each registered CSI driver gets a 5 s health and limit check, even without a mount. A nonempty inventory still goes out every 30 s.

Outside discovery, connected agents send heartbeats every 10 s and check for orphaned containers every 60 s after sync. Built-in network policy checks run every 3 s only while Pods require a guard. Metrics and workload probes use their configured intervals. This inventory covers the loops reviewed in Spec 18.

Keep elections and Lease renewal. The [controller manager](../../src/kube/controllers/mod.rs) already waits on the store and the earliest scheduled work. The [Service proxy](../../src/kube/agent/proxy.rs) already waits for notifications in steady state. Preserve its batching and failure retries.

## Rules for every conversion

1. Subscribe before taking the initial snapshot. Drain changes that arrived during the read. Reconcile against current authoritative state. A notification means something may have changed.
2. Bound memory by active keys and a fixed queue limit. Coalesce repeated invalidations of the same key. Preserve ordered watch records, log bytes and individual container attempts. A change during processing schedules another pass. Limit concurrency and keep unrelated keys moving.
3. On overflow, invalidation, reconnect or incomplete reads, mark the affected scope dirty and rebuild it. Reserve a resync signal outside the bounded queue so saturation cannot lose it. Retry transient failures with jittered backoff, starting at 100 ms and capped at the old polling interval. A fresh change can interrupt backoff.
4. Check identity and generation again before publishing asynchronous results. Cancel old work on shutdown, feature deactivation, leadership loss or last subscriber departure. Release descriptors, watches, task handles and per-key state. Never hold store locks across I/O.
5. Make degraded operation visible. Count the reason, time spent polling and recovery. Fall back to the existing cadence when notifications are unavailable or unreliable. For filesystem discovery, rescan every 5 minutes as a safety check for silent event loss. Keep stricter freshness requirements below.

## Implementation order

### 1. Establish the baseline, then remove idle API work

Land the measurement fixture and failure tests first. Start with unguarded watches without bookmarks. In that case `tx.closed()` and the request deadline already cover cancellation. Omit the interval. Preserve the existing [node identity guard](../../src/kube/node_authz.rs), checks before delivery, bookmark progress, same-revision replay and lag recovery. Test a quiet disconnect, a stalled client, access invalidation and expiry with queued data.

For aggregation, signal changes to APIService specifications, backing Services and their endpoint data. Use a narrowly scoped generation signal like [the store's APF change notification](../../src/kube/store.rs). Avoid waking a new consumer on every unrelated write. Rebuild dependencies on resync and ignore self-generated status changes. Discover on every server, write status only with current write authority and restore local discovery on removal. Keep bounded independent probes for delegated services at the existing cadence. A backend can fail or change its discovery response with no object update. Test that a stalled backend cannot delay another or overwrite a newer registration.

### 2. Share filesystem notifications

Share one lazily opened Linux inotify descriptor within each Tokio runtime. Keep independent runtimes isolated so stopping one cannot strand another reader. Share directory watches with reference counts. Filter by interested paths and keep blocking reads and RPCs off the notification reader. Watch parents before enumeration, including the nearest existing ancestor for missing directories. Rearm after replacement. Keep polling on unsupported platforms or watch exhaustion. Measure descriptor and kernel watch counts separately.

**CSI and DRA.** When the node and server enable an integration, observe `/var/lib/kubelet/plugins_registry` and the parents of advertised endpoints under `/var/lib/kubelet/plugins`. Preserve CSI's link requirement. Handle a late server welcome and a driver installed after startup. One `GetInfo` identifies the registrar type. Dispatch only to the enabled handler. Invalidate the cache on removal or change of either socket, including replacement at the same path. Reject stale RPC completions. Keep path checks, protocol validation, duplicate-name exclusion, bounded parallelism, timeouts and separate CSI and DRA limits. A noisy driver must not evict a valid driver of the other type. Coalesce socket bursts for at most 50 ms. Track registration by path, device, inode and change time. An unrelated file write must not force a new handshake.

Send CSI inventory on connection, reconnect and change, including the loss of the last driver. When the server advertises `csi_empty_repair`, it uses its existing store subscription to restore a deleted or stale empty CSINode for that session. Retry failed repairs after 5 s. Keep the 30 s report for older servers and nonempty inventories. Probe registered drivers with `NodeGetInfo` every 5 s over the existing connection. Recheck identity and capabilities on changes and on the first probe after 30 s. Revalidate on RPC failure. Avoid repeated registration handshakes for unchanged healthy drivers. Preserve DRA's endpoint check at use and both journals through disconnects. Test delayed listen after socket creation, endpoint-only restart, duplicate names, mixed drivers, driver death with the socket left behind, mount and claim recovery, and an agent restart.

**Authentication.** Watch the configured path, its parent and any resolved target needed for symlink swaps. Reopen and validate the complete bounded file on change. Preserve startup rejection, the last valid configuration and the reload failure indicator. Check metadata every 30 s for valid, directly watched local Linux files with one link. Keep 5 s checks for symlinks, other filesystems, watch failures and failed reloads. Fall back to rereading when metadata cannot establish freshness. Test in-place writes, atomic rename, invalid input, deletion and repair using accepted and denied requests. Never record configuration contents.

**Logs.** Reuse the incremental cursor on `main`. The review branch rereads the whole active file on quiet crun and Docker follows. Isolate the cursor change in the baseline if backporting. Subscribe before reading, drain through EOF, then wait for append, truncation, rotation, final flush or cancellation. Drain the old descriptor before switching files. Share notifications across readers with independent offsets and backpressure. Track matching container additions and removals for live queries. Preserve CRI partial records, stream identity, tail and time filters. Replace CRI's per-reader status check at EOF with the shared exit signal once available. Keep a bounded fallback if the signal is unreliable. Test quiet followers, a slow client beside a fast one, same-name replacement, a final write racing exit and prompt cancellation.

### 3. Use completions and explicit deadlines

**CRI.** Subscribe to `GetContainerEvents` and reconcile on startup and reconnect. A stop or delete is a hint. Confirm status or absence for the same attempt before reporting one exit. Preserve Created and Unknown states and protect attempts created during a list. Trigger immediate reconciliation when `try_send` fails. Wake the exit tracker when an attempt is first recorded. Keep the 3 s fallback for unsupported or interrupted streams, unconfirmed attempts and sandboxes without reliable events. Stop periodic lists when no attempts need tracking. On Linux, obtain each running process ID from containerd verbose status and confirm the same owned attempt and PID after opening its pidfd. Limit setup to eight parallel lookups. When the stream is connected and every active attempt has a live pidfd, audit every 30 s. Treat descriptor readiness as a hint and confirm the exit through CRI. Resume short checks if any attempt loses coverage. Test a dropped event on a healthy connection, overflow, out-of-order events, runtime restart and reused Pod names.

**HPA.** Signal the controller queue when a metric read, scale read or scale write finishes, including error and cancellation. Retain deadlines, conflict retries, concurrency limits and stabilization history. Recheck target UID, resource version and leadership. Replace the target mid-request and prove an old completion cannot scale the replacement or repeat a completed write.

**Event expiry.** Consolidate the two scans in the controller. Track one deadline per logical Event, update it on refresh, and rebuild on restart or leadership change. Use the latest applicable timestamp, including `firstTimestamp`. Recheck identity and time before a conditional deletion. Cover both API representations, collisions, one-sided records and partial deletes. Batch due work. Preserve the one-hour TTL. Never delete early or retain an expired record more than 60 s past its deadline in healthy operation.

**HA and UI.** Keep server Lease renewal. On leadership acquisition list current Leases, track renewals and arm the earliest 30 s expiry. Recheck timestamps on wake, handle clock changes, and repair an externally altered published endpoint. Verify failover and silent expiry with no later write. For the UI, follow the Pod list/watch pattern from the Node list's resource version. Recover from expired history and reconnect. Preserve list-only access with the existing fallback when watch is forbidden. Measure UI costs separately.

### 4. Switch the defaults

The default switch depends on the registry watcher, socket guards and compatibility tests. The UI and other independent changes can ship separately. Adapt the existing [CSI](../../bench/csi-integration-e2e.sh), [DRA](../../bench/dra-e2e.sh) and [device plugins](../../bench/device-plugin-e2e.sh) fixtures to start clean nodes with no enable flags. Add a phase that installs, uses, removes and reinstalls each driver without restarting the agent. Retain the existing restart tests. Include a mixed run with all three registered. Keep CSI hostpath and fault-injecting mocks in separate runs.

Keep two non-conformance passes. **Batteries included** uses the new defaults without installed plugins. **Extended** adds the drivers or runtime selected by each test. Update the pinned v1.37.3 fixture checks from `test/kubernetes-nonconformance-137` to verify effective capabilities and actual registration independently. Preserve negative controls, including cases 1120–1122 with the requested CSI driver deliberately absent. Never count flag activation as proof of driver operation.

## Benchmark protocol

### Existing starting point

Use fresh disposable Linux guests on Fedora amd64/KVM and Apple silicon arm64/HVF. Compare within one host, architecture and role. Follow [the VM setup](../../bench/SPEC13-FOOTPRINT.md) and [release training procedure](../../bench/PGO.md). Keep each binary beside its matching shim. Use isolated guest credentials and no external hosts or cloud resources.

This smoke run exercises the existing [bundled fixture](../../bench/run.sh) with zero and five Pods. Set `BASE` to the absolute Linux release binary and `BENCH_IMAGE_SHA256` to the verified Ubuntu image digest. Run from the repository root. Use a new output directory for every trial.

```bash
set -eu
: "${BASE:?}" "${BENCH_IMAGE_SHA256:?}"
unset BENCH_HOST_kubecrun BENCH_VM_FUNCTIONAL_TCG KEEP_VMS LITEK8S_SHIM
mkdir -p target
trial=$(mktemp -d "$PWD/target/spec18.XXXXXXXX")
BENCH_WORK="$trial/vm" OUT="$trial/results" LITEK8S_BIN="$BASE" \
  BENCH_IMAGE_SHA256="$BENCH_IMAGE_SHA256" KUBE_ARGS= \
  VM_CPUS=1 VM_MEM=512 BENCH_DISK=8G BENCH_DATA_DISK=8G \
  SETTLE_SECS=60 IDLE_SECS=300 bench/run.sh kube-crun
```

### New measurements to implement

Add a paired runner and offline report under `bench/`. Reuse the VM lifecycle, shim staging and [capacity accounting](../../bench/capacity.py). The smoke run alone cannot measure individual wakeups or validate the matrix. Pin workload images by digest for qualification. Keep TLS, RBAC, observability, host load, kernel, runtime, toolchain, build options, training recipe and workload seed matched. Verify binary and shim hashes in each guest. Reject a missing required driver, an unexpected registration in a negative control, mismatched effective flags, incomplete samples, counter resets, unexpected skips or missing expected tests.

| Trial | Controlled inputs | Required observation |
| --- | --- | --- |
| Bundled | 1 vCPU, 512 MiB, separate 8 GiB OS and data disks. Run 0, 1, 5 and 20 Pods. Open 0, 1 and 100 quiet watches separately | Idle and loaded cost, watch delivery, cancellation and return to baseline |
| Enabled, unused | Same guest with all eight effective flag combinations and no drivers. Exercise the new no-flag default separately | Verify server and node settings, empty inventories, ordinary Pod startup and no allocation calls |
| Extended | Use [Spec 12](../../bench/spec12-cluster.sh) profiles `csi` for hostpath and `containerd` for CRI. Extend `bundled` with the upstream CSI mock, DRA test driver or mixed devices. Run each separately, then compatible combinations | Discovery, real I/O, claim delivery, exit and cleanup. Match resource sizes within each pair and label larger guests separately |
| API and files | Add and remove an APIService, change its backing endpoints, stop its backend, replace an auth file and rotate logs. Use 1 and 20 followers on a quiet file, then 100 numbered lines/s for 60 s | Correct discovery, authentication outcomes, ordered delivery and the final byte after exit |
| Controllers and clients | Delayed HPA adapter, 1,000 Events with staggered refresh, three HA voters with leader transfer and a separate UI client | Completion latency, exact expiry set, endpoint convergence and correct Node totals after reconnect |

For each affected row run steady state, changes, failure and recovery, then teardown. Inject notification overflow, watch loss, startup races and a burst of 1,000 changes to one key alongside a change to another. Verify both converge against an independent fresh read. Use controlled time for long deadlines in unit tests and at least one real expiry per affected timer in integration tests. Repeat subscribe/change/drop 100 times and check for retained resources.

### Pairing and evidence

- Freeze the pre-change build A and candidate B. First run three A/A pairs to estimate noise. Run at least five A/B pairs alternating which build runs first. Use a fresh VM per build, settle for 60 s, measure 300 s idle and include a separate 15-minute quiet run to expose recovery scans. Repeat cold and warm starts. Keep all raw rounds, including failures.
- Compare A and B with **identical effective settings**. On A enable only the selected features. On B explicitly disable the others. For the default switch, confirm fresh no-flag B matches B with all three explicitly enabled on an eligible host. Use the same alternating paired design for two additional comparisons. Pair B with no flags against B with all three off for the combined idle cost. Pair B against A with no flags on either for the user-visible change. Test fresh and upgraded data directories separately. Repeat against the previous accepted change and against the original A for the combined result. Never attribute a change of runtime, image or driver to the event mechanism.
- Report CPU as `100 × Δusage_usec / elapsed_usec` for the service cgroup. Separate core, helpers, workloads and third-party processes following Spec 16a. Record idle and peak PSS, anonymous and file-backed PSS, cgroup memory, guest `MemAvailable`, OOMs, file descriptors, watches, tasks and queue depth. Count an integrated agent once.
- In separate matched diagnostic runs count timer firings, notifications, reconciliations by cause, queue overflows, retries, directory scans, file opens and bytes read, LISTs and RPCs by method. Measure scheduler wakeups per second for the process threads with guest scheduler tracing where available. Report unavailable tracing explicitly. Context switches and timer firings are separate measures. Keep tracing out of the primary CPU runs.
- Use one monotonic clock per observation. Time stimulus to verified effect, including socket readiness to usable driver, write to API visibility, log flush to receipt, runtime exit to Pod status and failure clearance to recovery. Record raw samples, errors and timeouts. Use at least 100 trials per fast path for p50/p95/p99. Show individual values for rare disruptions. Also report Pod Ready p95, API p99, throughput and CPU per completed operation.
- Save a manifest with revisions, hashes, configuration, topology, versions, seed and order. Retain per-window samples, latency records, expected and observed test names, validation results and a reproducible report. Omit credentials and payloads. Show per-pair differences, median and range by scenario and architecture. Test the report offline with missing, duplicated and reset samples.

## Acceptance and rollout

1. **Correctness comes first.** Run the affected tests beside each implementation, then `dev/cargo test` and the relevant disposable integration fixtures. Include both bundled and extended regression selections with identical expected names on A and B. Retain the historical record. For the new default, compare with the equivalent explicitly enabled A fixture. Guard against incompatible test selections by checking the expected names before starting. Require every new assertion to execute and pass. Reject new failures, missing records, duplicate effects, stale writes, lost access checks, leaks or unbounded queues.
2. **Verify idle behavior.** In healthy quiet windows require zero periodic checks for unguarded watches without bookmarks, zero idle aggregation lists without delegates after initialization, and zero repeated registration handshakes for healthy unchanged drivers. Target at least 90% fewer registry scans per node and 90% fewer quiet log polls per active reader over 15 minutes. Use each matched A count as the denominator. When A is zero, require zero on B and report absolute counts. Report required health, metadata and recovery work separately. Verify disabled integrations add no dedicated tasks or watches.
3. **Preserve responsiveness.** Proposed p95 targets are 500 ms for a healthy local driver to register, 1 s for a valid local auth update and 100 ms for a flushed line on a local quiet stream. Preserve existing safety deadlines and require recovery from a missed CRI exit within the old 3 s polling interval plus measured RPC time. Validate recovery with the fast path deliberately disabled.
4. **Decide from paired data.** For each metric use the largest absolute A/A paired difference as the initial noise bound. Claim improvement only when the median paired change beats that bound and at least 80% of pairs agree. Investigate any repeatable regression in CPU, memory, throughput or tail latency before accepting a step. If noise masks a change, lengthen the window or add pairs and report the result as inconclusive until resolved. Report reduced polling separately from measured CPU savings.
5. **Gate the new defaults.** On a fresh, eligible node the no-flag run must show all three capabilities and pass late installation. Proposed maximum added idle cost versus B with all three off is 1 MiB core PSS and 0.02 percentage points of one CPU core per node. Check each role separately. Require the median paired increase plus the A/A noise bound to fit each budget. If measurement noise alone exceeds a budget, improve precision before rollout. Retain the [Spec 16a](16a-capacity-benchmarks.md) capacity checks and report pre-existing misses separately.

Ship each conversion independently after its checks. On failure revert that conversion, retain the fixture and replay the failure. Run the combined matrix before releasing the default switch. Publish the measured cost with no driver, an idle driver and an active workload separately.


## Focused checks for quiet workloads

Run the same native tests on each revision. Commit `5815a407` adds the
fixtures to the previous implementation. The default short run exercises
the behavior. Use a longer window for operation counts.

```sh
SPEC18_QUIET_SECONDS=62 dev/cargo test --lib spec18_quiet -- --nocapture --test-threads=3
```

Require three passing tests and four `spec18-quiet` JSON records. Count
RPCs for one registered CSI driver and for a running container with its
sandbox, reports for an empty CSI registry, and metadata checks for a
local authentication file. The fixtures use private Unix sockets, mock
gRPC services, a real process and an atomic file replacement. The CRI
stream deliberately sends no exit event. Record setup separately from
quiet work and measure exit confirmation and configuration reload after
the quiet window. These counts cannot establish CPU or memory savings.

### Fedora quiet workload results

On Fedora Linux amd64, all three matched serial runs per revision passed. Each
test observed a 62 s quiet window. To repeat the serial comparison, use the
command above with `--test-threads=1`. The counts below exclude setup and
recovery. Baseline `5815a407` produced identical counts in all three runs. The
final column gives each run at `f1ef7784` in order.

| Operation per 62 s | Baseline | Final samples |
| --- | ---: | ---: |
| CRI list calls, containers and sandboxes combined | 40 | 4, 4, 4 |
| Empty CSI inventory reports | 2 | 0, 0, 0 |
| Registered CSI driver RPCs | 36 | 16, 16, 14 |
| Authentication file metadata checks | 12 | 2, 2, 2 |

The 12 `NodeGetInfo` calls and two nonempty reports remained in each sample.
Each of `GetPluginInfo` and `NodeGetCapabilities` fell from 12 calls to one or
two. The CRI fixture made no status calls during the quiet window. The
baseline detected the deliberately unreported exit with two list calls in
795.502, 800.612 and 801.573 ms. The final build used one `ContainerStatus`
call in 2.029, 2.000 and 2.040 ms. The stimulus has a fixed offset from
startup, so the baseline times depend on where the exit falls in its polling
cycle. Setting up the Linux process watches costs two verbose status calls per
running attempt and holds a descriptor while watching.

Authentication reload took 1.882, 2.920 and 1.850 ms on the baseline and
2.762, 1.877 and 1.814 ms on the final build.

In a separate parallel run, four of five baseline samples fell back to the
timer when another test's Tokio runtime stopped. An intermediate revision also
timed out on CSI removal. The final revision isolates readers by runtime and
passed three parallel samples. Tests covered runtime shutdown, a missing PID,
CSINode repair, symlink recovery and HTTP authentication. These samples
measure operation counts on local fixtures. They do not establish production
throughput, tail latency, CPU or memory savings.

## Fedora runner

[spec18.py](../../bench/spec18.py) provisions fresh KVM guests. Train each
amd64 binary and its matching shim independently with one codegen unit and
level `s`. Retain the role maps and build receipts. See
`python3 bench/spec18.py run --help` for the required artifact paths,
revisions, recipe and verified guest image. The default plan uses three
control pairs and five pairs per comparison. Repeat with `--pods 1`, `5`
and `20`, with `--watches 1` and `100`, and with `--seconds 900`.
For a single mask use `--scenario noise --scenario mask-0` through `mask-7`.
The bit order is CSI, DRA and device plugins. Run
`python3 bench/spec18.py report DIRECTORY` offline to validate and summarize
the trials. Run driver fixtures separately with `SPEC18_VERIFY_DEFAULTS=1`
on the candidate. The bundled trial alone cannot establish driver operation.
Use `--diagnostic` in a separate run to collect per-trial counter deltas in
`diagnostics.json`. An empty baseline counter set means instrumentation was
unavailable. The guest independently counts registry directory opens and
closes on both builds. Concurrent opens can coalesce, so report these apart
from the application's scan counter. A private tracefs histogram counts
`sched_wakeup` events for the service threads. When the guest lacks tracing
or its thread membership changes, the report includes the reason instead of
a rate. The `defaults` scenario uses fresh data on both sides.

Run `--scenario upgrade` separately. Both sides start A without flags and
persist a marker. One restarts A and the other switches to B, also without
flags. The guest checks the original Node and ConfigMap UIDs, both policy
files and all three effective settings. Both sides must remain opted out.

For the combined driver check, use a fresh `BENCH_WORK` with
`SPEC12_PROFILE=csi` and `SPEC18_VERIFY_DEFAULTS=1` exported. After
`bench/spec12-cluster.sh up`, run the following from the checkout and
tear down with `bench/spec12-cluster.sh down` even on failure.

```bash
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" SPEC18_MIXED=1 \
  bench/dra-e2e.sh litek8s
```

The DRA consumer writes its Pod UID to a CSI volume on lk2. The device
plugin test allocates devices on that worker and restarts its agent. After
claim handoff the next DRA consumer must read the same bytes. Keep this
larger fixture separate from the small-host idle measurements.

For matched upstream cases use `compat/conformance_runner.py --non-conformance`
with identical named suites and seeds on A and B. Set an explicit
`KUBECONFIG` for each local Spec 12 fixture. For A only, export
`SPEC12_REQUIRE_PLUGINS=1` before provisioning, then pass
`--spec18-baseline "$BASE" --revision 6524ecf1dc68635fbc8d5d74c65fd371bd8aaa8a`
to the runner with the same absolute `BENCH_WORK`. A lacks capability
annotations, so the preflight checks the live binaries, flags, sockets,
DRA annotations and owned CSINodes instead. For B omit those overrides.
Use the bundled fixture for `csi-absent` and `dra`. The latter exercises
the control plane with synthetic devices and no node plugin. Use the CSI
profile with `SPEC12_CSI_DEFAULT=1` for hostpath and the containerd
profile for CRI.
