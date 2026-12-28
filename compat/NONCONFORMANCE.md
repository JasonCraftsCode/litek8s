# Kubernetes v1.37.3 cases outside conformance

The release binary lists 3,206 unique specs. Removing the 462
[`[Conformance]` cases](CONFORMANCE.md) leaves **2,744** candidates,
2,380 parallel and 364 serial. Their sorted, newline-terminated names
have SHA-256 `239fa63b35ff8f5c64475ec04cebabc025f5e050c7de5df331d7e3acba1bb258`.
The [runner](../CONTRIBUTING.md#upstream-cases-outside-conformance) checks
that digest against the pinned binary on every named run.

For the current investigation, see the [Spec 13a run record](../docs/specs/13a-nonconformance-status.md)
([Español](../docs/es/specs/13a-nonconformance-status.md)). The historical
totals below combine multiple builds and fixtures.

## Complete inventory and Fedora coverage

The [catalog](nonconformance-catalog-v1.37.3.csv) has one row per
upstream name. [Query it or verify a run](../CONTRIBUTING.md#all-2744-non-conformance-tests)
by zero-based ID. Review `requirement` before selecting a case. Use the
`suites` column for recurring checks, including checks repeated on other
profiles. A case can have high impact even when its driver is unavailable.

- **P0** covers data loss, access control, isolation, availability and
  confirmed production-facing regressions.
- **P1** covers operation of common workloads, APIs, controllers and
  integrations. **P2** covers narrower features and exploratory stress,
  timing or provider diagnostics.
- `profile` identifies the primary test environment or the reason for
  exclusion. `x86_64`, `revision` and `batch` describe the evidence on
  that environment. Rows from the [earlier ledger](nonconformance-results-v1.37.3.csv)
  use `prior` and its last completed matching revision. `prior_other`
  retains observations on different fixtures as profile, revision and
  verdict. The three ARM64 columns preserve the historical Mac runs.
- `source` is the upstream file and line. `spec` is the literal
  `--list-tests` name. For 28 names the JUnit reporter appends a kubelet
  minimum version label. The checker verifies each observed suffix and
  both phases against the pinned dry run.
- `passed` and `failed` are live outcomes. A setup failure or a timeout
  can prevent the intended assertion from running. `mixed` preserves
  conflicting results on the same build. A later build can supersede an
  older verdict. Repeated runs of a case count once in the table.
- `skipped` means upstream skipped the selected spec. `interrupted`
  means execution started without a final verdict. `unverified` records
  evidence insufficient for a functional verdict. `blocked` means a
  prerequisite failed on the designated fixture. `unrun` means no
  verified live report was available for the selected fixture.
- `incompatible` records an unmet platform, feature, provider or
  upstream driver requirement without claiming a live attempt. Windows
  nodes, public cloud disks and unsupported volume sources are examples.
  No skip, interruption or absent result counts as success.

**1,500 distinct names have a pass, fail or mixed verdict on the
selected x86_64 fixture**, up from 398 in the earlier exploration.
Including upstream skips, interruptions and inconclusive checks, 1,688
names have live evidence on that fixture. The remaining 1,056 lack a
live result there. No ARM64 run fills a gap in the Fedora column.

| Fixture or exclusion | Total | Passed | Failed | Mixed | Skipped | Interrupted | Blocked | Unverified | Incompatible |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bundled | 1,216 | 701 | 444 | 3 | 33 | 5 | 0 | 30 | 0 |
| containerd | 4 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| csi | 160 | 74 | 25 | 0 | 54 | 0 | 0 | 7 | 0 |
| csi-mock | 138 | 12 | 50 | 0 | 3 | 1 | 72 | 0 | 0 |
| dra | 146 | 21 | 107 | 0 | 2 | 1 | 15 | 0 | 0 |
| capacity | 19 | 18 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| zones | 9 | 2 | 7 | 0 | 0 | 0 | 0 | 0 | 0 |
| dual-stack | 31 | 30 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| infrastructure | 631 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 631 |
| unsupported | 282 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 282 |
| windows | 39 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 39 |
| upstream | 69 | 0 | 0 | 0 | 52 | 0 | 0 | 0 | 17 |
| Total | 2,744 | 862 | 635 | 3 | 144 | 7 | 87 | 37 | 969 |

### Which tests passed with just litek8s?

Run `python3 compat/nonconformance_catalog.py --csv` for the annotated
inventory. The source CSV retains the historical verdicts. The export
adds `bundled_pass`, `setup`, `extensions`, `setup_note` and `assessed_outcome`.
A blank extension means no extra cluster plugin has been identified.
Always check the setup and prerequisites. No deployment label promises
that a failed test will pass after installing a plugin.

| Setup | Cases | Credited passes | What the run establishes |
| --- | ---: | ---: | --- |
| bundled | 1,233 | 721 | 701 passes on the bundled profile, 16 DRA checks without a node driver, 732–733 on larger nodes and 1087–1088 across three zones |
| extension | 397 | 124 | 73 hostpath CSI, 30 dual-stack, 12 CSI mock, 5 DRA driver and 4 containerd runtime checks passed |
| fixture | 148 | 16 | Larger HPA tests passed using containerd and external CNI. Their dependency on those extensions is unproven |
| feature | 283 | 0 | Missing functionality, including native volume sources that a CSI driver cannot replace in these tests |
| provider | 527 | 0 | Provider-specific checks, including private platforms and the parameterized provisioning case |
| windows | 42 | 0 | Windows workers, including three node log queries outside sig-windows |
| excluded | 114 | 0 | Upstream exclusions, unsupported driver combinations or mutually exclusive provider checks |

Batteries included now covers 40 DRA cases without a node driver and
the three CSI scheduling cases that require an absent driver. Fresh eligible
Linux nodes enable the interfaces by default. The catalog preserves the
original profiles and verdicts from runs with explicit flags.

The [default emptyDir control](https://github.com/kubernetes/kubernetes/blob/f81a9c5f95912fd97b7c8aa4966301aeae84a253/test/e2e/common/storage/empty_dir.go#L316-L321)
in 1536 omits the mode and checks for 0777 inside the container. Run it
alone on bundled Linux. Its historical profile remains `unsupported`.
The explicit modes in 1537 and 1538 still require EmptyDirVolumeMode.

The 721 passes used crun, built-in networking and local storage with no
additional cluster plugin. They still require Linux host tools, images,
test workloads and the indicated hardware or node topology. They span
multiple revisions. Use `--bundled-pass --csv` for the exact names.
`unproven` includes tests never attempted on this stack. Test-supplied
workloads such as an admission webhook do not count as installed plugins.

The [parameterized provisioning loop](https://github.com/kubernetes/kubernetes/blob/f81a9c5f95912fd97b7c8aa4966301aeae84a253/test/e2e/storage/volume_provisioning.go#L239-L266)
in 1534 bypasses every storage class on local and skeleton. The export
therefore credits 861 of 862 recorded passes. Require a supported provider
and evidence of actual provisioning before promoting that result.

### How to use the results

Read a row as evidence for that test, revision and configuration. The
table combines multiple releases, debug builds and targeted reruns.
It cannot measure the pass rate of a single release or compare processor
architectures. A group of failures can share one cause. For example,
181 filesystem cases initially waited for static claim binding before
reaching their main assertions.

The expanded Fedora runs used the stock Linux amd64 test executable
(`8cc673218a2768e651d477de460ecb10cf3eed5ac645d64de610f47076075671`)
and seed 137003. The baseline for the expansion was the native musl
build at `25422ea4`, SHA-256
`bfb51510155b4fad140d5d70219a3d9db9e28b687d0118182cd1b4d7f4f938f5`.
The final product build `57478eb5` has SHA-256
`2c526f922c1dc26972b5f49e4a11b666e383aac241bb4fc393d950b393a4780d`.
The Fedora evidence directory is `~/.cache/litek8s-2744/<batch>/`
for the new runs. Raw JUnit and driver logs stay private. The prior
ledger uses separate archives. VM memory pressure caused intermittent
connectivity loss. Treat timing failures and failed image pulls with care.

The standard bundled fixture uses 1 vCPU, 512 MiB and separate 8 GiB
system and data disks per node. The driver runs separately. Use the
following results to choose the next checks.

1. **Bundled isolation and data integrity.** Rerun access, ownership,
   storage and availability first. Case 1070 got HTTP 200 for
   `/healthz` where the test expected 403 for a caller granted
   `nodes/configz` on two fixtures. In 345, a client excluded by
   LoadBalancer source ranges still received HTTP 200. Prioritize both
   access checks. Keep alpha credential ownership
   cases 172, 179 and 189 separate from ordinary ServiceAccount tests.
2. **Static disks.** Case 2568 passed after the binder learned to select
   a compatible classless volume at `77cf94eb`. The nine pinned storage
   cases passed together. The subsequent changes support static pools
   and node-aware delayed binding. On `e6a3b3da`, 95 of 192 previously
   failing cases produced passing JUnit. The table credits 65 of those.
   Thirty negative tests could succeed through blanket subPath rejection.
   Of the 97 failures, 66 hit that rejection, 18 had group ownership
   mismatches, seven required a loop device and six failed block prebinding.
   The stress workload completed all 40 Pods.
3. **Mounts.** At `8aa65196` the agent stopped substituting scratch
   space for an unsupported mounted volume source. Live probes on that
   revision rejected mounted NFS, iSCSI, generic ephemeral and FlexVolume
   sources. The emptyDir and unused-volume controls succeeded. At `be393417` it
   started passing inline hostPath and static local subpaths separately
   to the runtime for resolution on the mount host. Docker and CRI
   reject those subpaths when they cannot pin the source. The Rust
   suite passed on Fedora. The live rerun was stopped before it could
   supply evidence. The older failures and unverified cases remain.
4. **Resources and controllers.** The 255 resize and restart cases
   initially recorded 81 passes and 174 failures. At `e6a3b3da`, 25 of
   29 selected admission cases passed. At `57478eb5` the agent omitted
   empty allocations on BestEffort containers. Both BestEffort tests
   (738–739) and controls 737 and 743 passed on 512 MiB nodes. Two
   750 MiB requests (732–733) reached the intended quota check and
   passed on 2 GiB nodes. Keep those two outside the small-node suite.
   Check cgroup settings, OOM adjustment and deferred resizing
   separately from admission.
   The 300-Pod cases 550 and 552 exhausted control-plane guest memory.
   Case 831 retained 1,000 Pods after the garbage collection deadline.
   DRA quota counted the claim in 59 but missed its device consumption.
5. **Storage plugins.** Use the hostpath CSI fixture for actual I/O and
   the CSI mock for call ordering and error injection. All nine CSI
   checks on `e6a3b3da` passed, including the required FailedMount
   event for a competing ReadWriteOncePod consumer (1299). The ten mock
   reclaim-policy cases passed. Both mock driver variants could report
   successful publication without a mount visible on the node. This
   blocked 72 cases, including 39 also requiring active SELinux. Check
   capacity enforcement (1230) and final staging error handling (1211).
   The separate 153-case hostpath CSI run had 74 JUnit passes,
   25 failures and 54 skips. Seven generic ephemeral passes lacked
   evidence of a Pod-owned claim, leaving 67 credited passes. Five
   retries passed with warm images and four needed 48 GiB OS disks
   after the 8 GiB disks filled. Check volume limits (1346), RWOP
   preemption (1300) and VolumeAttributesClass protection (1276, 1321).
6. **Topology and network plugins.** Six nodes in three zones placed
   15 Pods across the zones in a 6/5/4 split in both scheduling checks.
   All seven traffic-locality checks failed. Check EndpointSlice hints
   and routing preferences together. The separate dual-stack fixture
   used crun 1.14.1, CNI 1.8.0, kube-router 2.10.0 and kube-proxy
   1.33.13 on two nodes. Of 28 cases, 26 passed initially. Case 426
   lacked a public IPv6 route and 488 stalled with only one address.
   At `f84baf6f`, 486–490 all passed. Four diagnostic Pods confirmed
   the ordered IPv4 and IPv6 values in both `status.hostIPs` and
   `status.podIPs`, including host-network Pods.
7. **Device allocation.** Keep the seven recurring DRA allocation
   tests separate from tests of registered node plugins. The expansion
   added 123 live cases, with 15 passes, 105 failures, two hugepage
   skips and an interrupted validation loop (983). Fifteen more need
   at least 500 MiB per Pod and alpha device resource mappings. Test
   selector-only ResourceSlices (965–966) and device status updates
   (967) separately. Registration succeeded in 1039. Several v1beta1
   drivers completed preparation before failing environment checks.
   The v1-only driver in 1048 could not register.
8. **Capacity and runtime configuration.** On three 2-vCPU, 2.5 GiB
   nodes with containerd 2.1.6, runc 1.3.4 and CNI 1.8.0, all four
   RuntimeClass checks passed with a configured test-handler. The
   built-in HPA passed 16 of 17 larger scenarios. Case 208 still
   reported FailedGetResourceMetric with a 500m Pod-level request
   and stayed at one replica for 15 minutes. The capacity results
   mix two setups. Only 732 and 733 used 2 GiB bundled nodes.

## What to run first

Start with P0 for the profiles the installation uses. These scenarios
exercise isolation, credentials, persistent data, service availability
and the first reproduced defects. Run P1 next for operator workflows,
routine management and specialized device allocation. Keep failing cases in the
[manifest](conformance-data/nonconformance-v1.37.3.json) and verify fixes on
the same fixture. Retain them as regression tests after they pass.

| Priority | Suite | Cases | What a failure can mean |
| --- | --- | ---: | --- |
| P0 | `bundled-regressions` | 8 | Incorrect discovery, request handling, Pod deletion, readiness or traffic routing |
| P0 | `bundled-access` | 17 | Collection deletion admission, node access to Secrets, workload identity or container security restrictions |
| P0 | `bundled-ownership` | 14 | Projected files inaccessible to a non-root user, incorrect volume ownership or missing memory limits |
| P0 | `bundled-policy` | 8 | Invalid port ranges admitted or connectivity persists after a policy change |
| P0 | `bundled-availability` | 19 | Rollout, adoption, eviction or disruption budgets fail to protect a workload |
| P0 | `bundled-storage` | 9 | Incorrect claim retention, deletion protection or binding |
| P0 | `bundled-static` | 8 | Local PVs bind on the wrong node or fail to satisfy StatefulSet placement |
| P0 | `bundled-resize` | 27 | Admission accepts invalid resource changes or corrupts running container allocations |
| P0 | `bundled-crd` | 15 | Schema changes block valid operator updates or admit invalid custom resources |
| P0 | `bundled-ordinals` | 4 | Moving the start ordinal leaves the wrong stateful replicas running |
| P0 | `containerd` | 14 | Runtime or CNI changes alter access, permissions, readiness or connectivity |
| P0 | `bundled-drain` | 2 | Terminating but still serving backends cannot drain traffic during replacement |
| P0 | `csi-conflict` | 1 | A competing Pod takes an exclusive volume or waits without a mount failure event |
| P0 | `csi-lifecycle` | 5 | Subpaths, persistence, I/O or dynamic volume cleanup fail with the upstream hostpath driver |
| P0 | `csi` | 3 | Claims disappear while in use or a workload cannot remount several volumes |
| P1 | `bundled-api` | 20 | Operators lose field ownership, quota tracking or garbage collection |
| P1 | `bundled-cli` | 22 | Apply, validation, exec, attach, port forwarding, logs or rollback fail |
| P1 | `bundled-probes` | 8 | Probes overlook failures or restart healthy containers |
| P1 | `bundled-services` | 10 | DNS, source IP, termination connectivity or NodePort lifecycle regress |
| P1 | `bundled-scheduling` | 11 | Jobs, topology, gates, affinity or taints change placement |
| P1 | `bundled-hpa` | 2 | Small ReplicaSets cannot scale up or back down in response to CPU usage |
| P1 | `dra` | 7 | Device claims cannot be allocated, shared or released |
| P1 | `csi-absent` | 3 | Scheduling ignores the missing driver's volume limit policy |

Batteries included has 214 named checks across `bundled-*`, `dra` and
`csi-absent`. The extended profiles add 23 checks with hostpath CSI or
containerd. Sixteen repeat bundled scenarios against a different runtime
or storage provider, giving **221 distinct names** and **237 profile-specific
checks**. The hostpath suites require the CSI provisioner as the default.
Keep local-path as the default for `csi-absent`. The seven DRA tests use
synthetic devices without a node plugin. They wait for scheduling,
allocation and release. Use [the example driver](../docs/dra.md)
separately to exercise device preparation, CDI injection, restart and
cleanup.

The runner verified all 23 suite selections in a dry run. The catalog
has 209 passes, 11 failures (40, 64, 227, 231, 266, 267, 315, 982 and
1120–1122) and one mixed result (112) among the 221 distinct names on
their primary fixtures. The three `csi-absent` failures were recorded
under `csi-mock`. A live run on the new bundled defaults is still due.
Of the 16 checks repeated on other profiles, 15 passed and one failed.
Case 1543 passed with crun and failed under
delegated CRI. The live results come from several revisions and
individual case runs.

The other 2,523 names remain outside these suites. These include driver
matrices for cloud disks, iSCSI, NFS and local devices, mock CSI drivers,
Windows workloads, disabled features and disruptive operations. The
[catalog](nonconformance-catalog-v1.37.3.csv) records priorities and
prerequisites for all of them. Promote cases by checking
the upstream source, identifying prerequisites, pinning the exact name
and running the matching profile. Keep incompatible scenarios out of the
selection. Never turn a runtime skip or absent report into a pass.

## Interpreting the evidence

The older Mac archives combine two Linux ARM64 runs on larger guests.
The primary selection used the built-in HPA controller for 1,530 names
and the disabled controller for 1,214. It recorded 534 passes, 1,238
failures and 972 skips. A separate retry of the failures recorded 10
passes, 1,130 failures, four skips and 94 unrun cases. The archives
guided triage. Differences in revision, resources, controller settings
and concurrency prevent a direct architecture comparison.

The Mac archives are identified by the SHA-256 of their summary files.

| File | SHA-256 |
| --- | --- |
| `combined-bundled.csv` | `9d0dd767dc2cf38af11018a200f4a30b59fa281d677e6a9c9b0d866655a82269` |
| `retry-results.csv` | `2446a3356ef6185260619d5373f6e4f1a84e1515ac6c372596096cd2992c4881` |

## Earlier Fedora Linux x86_64 runs

The release baseline is litek8s 0.2.29 at `a444c19e`, SHA-256
`3879bfc16cff1b24ed42a65d678e2394599f3c1e865f582d433752cdc0b91e66`.
Functional reruns use separate native musl debug binaries. These tests
make no timing or memory comparisons between builds. The bundled fixtures
use three KVM guests, each with 1 vCPU, 512 MiB of RAM and two 8 GiB disks.

The first paired run of `bundled-regressions` passed one of eight on the
release and eight of eight at `bba6cca5`. There were no skips. A direct
CRD creation and discovery check also verified both served versions
returned the expected storage hash (`SSkbGylULRA=`). This matters because
the upstream discovery test can return early on CRD creation failure.
One Service test passed on the release even though inspection still found
a remote forwarding rule. The rerun checked the rules as well as JUnit.

### Release baseline and selection

The [Fedora case ledger](nonconformance-results-v1.37.3.csv) uses one row
per profile and exact upstream spec. Each revision column records the
batch and outcome. Blank priority and suite cells identify exploratory
cases. `unrun` means no verdict, including interrupted batches. Each
exploratory batch reports its audited outcome per case. The ledger keeps
separate named reruns, including conflicting evidence. Raw JUnit, logs
and disposable credentials stay out of the repository.

Across the release batches, **398 of 2,744 distinct names** reached a
pass or fail verdict. The 419 names selected on at least one profile
accounted for 560 profile-specific checks. Of these, 410 passed, 120
failed, two had both outcomes, five only skipped and 23 had no verdict.
For this comparison, a completed result takes precedence over an earlier
interrupted attempt. This was a targeted search for bugs. A pass fraction
from this sample cannot estimate Kubernetes compatibility as a whole.

The exploratory `delegated` profile combined containerd, external CNI
and hostpath CSI. The pinned `containerd` profile uses local storage.
The exploratory driver definition also generated 18 additional names
outside the stock inventory. Those checks yielded 16 passes and two
failures on crun with CSI, and one pass and nine failures with the
delegated stack. They are excluded from all stock inventory counts.

The original 197 checks all have release evidence, collected in several
batches. Each bundled and DRA node had 1 vCPU and 512 MiB. The pinned
containerd and CSI baseline used 2 vCPUs and 4 GiB per node. The Linux
e2e client ran separately. The named runs used seed 137003 and one
Ginkgo worker. Test IDs below are zero-based positions in the sorted
non-conformance inventory for this version only.

| Profile | Passed | Failed | Mixed |
| --- | ---: | ---: | ---: |
| Bundled | 131 | 35 | 2 |
| containerd with CNI | 7 | 7 | 0 |
| Hostpath CSI | 3 | 5 | 0 |
| DRA control plane | 0 | 7 | 0 |
| **Total** | **141** | **54** | **2** |

- The two mixed checks cover percentage-based eviction protection (112)
  and source IP preservation through ClusterIP (458). Keep their retries
  visible. Availability tests saw transient API saturation.
- Both attach clients (266, 267) hung and had to be terminated in the
  pinned CLI baseline. JUnit recorded failures. The CRI subpath case
  (1543) could not launch with the requested SELinux options. It did
  not measure the resulting file ownership.
- All seven DRA cases failed during setup. The admission policy needed
  CEL optional indexing. At `d9b87760`, the two simple claim scenarios
  allocated a device and scheduled the Pod, then stalled on deletion.
  The node had recorded a cleanup obligation before finding a driver.
- The `094d4af6` rerun passed 49/49, including all four starting ordinal
  scenarios that failed on the release. Both denied root workloads
  remained blocked before startup and now emitted a Warning with reason
  `Failed`. The non-root controls ran as UIDs 1234 and 10001.

### Same-revision rerun

The table combines results for the same Linux amd64 binary at
`e9088244`, SHA-256
`6763b6b5ee8a665ab8892689d16801640b8e9088ce1347ab9fe5c2d5cddf2cc9`.
Each spec counts once per profile. A pass and failure on that binary
count as mixed. A missing result remains unresolved unless a separate
run supplies a verdict. This table includes focused checks. The strict
suite verdict still fails on a skip, missing report or failed process.

| Suite | Passed | Failed | Skipped | Missing or unrun | Mixed |
| --- | ---: | ---: | ---: | ---: | ---: |
| `bundled-regressions` | 8 | 0 | 0 | 0 | 0 |
| `bundled-access` | 16 | 0 | 0 | 0 | 0 |
| `bundled-ownership` | 14 | 0 | 0 | 0 | 0 |
| `bundled-policy` | 8 | 0 | 0 | 0 | 0 |
| `bundled-availability` | 18 | 0 | 0 | 0 | 1 |
| `bundled-storage` | 8 | 1 | 0 | 0 | 0 |
| `bundled-api` | 18 | 2 | 0 | 0 | 0 |
| `bundled-cli` | 18 | 4 | 0 | 0 | 0 |
| `bundled-probes` | 8 | 0 | 0 | 0 | 0 |
| `bundled-services` | 9 | 1 | 0 | 0 | 0 |
| `bundled-scheduling` | 11 | 0 | 0 | 0 | 0 |
| `bundled-crd` | 15 | 0 | 0 | 0 | 0 |
| `bundled-ordinals` | 4 | 0 | 0 | 0 | 0 |
| `bundled-hpa` | 2 | 0 | 0 | 0 | 0 |
| `bundled-drain` | 2 | 0 | 0 | 0 | 0 |
| `csi-lifecycle` | 5 | 0 | 0 | 0 | 0 |
| `csi` | 3 | 0 | 0 | 0 | 0 |
| `dra` | 0 | 6 | 0 | 1 | 0 |
| `containerd` | 13 | 1 | 0 | 0 | 0 |
| **Total** | **180** | **15** | **0** | **1** | **1** |

**P0** recorded 114 passes, two failures and one mixed result out of 117.
**P1** recorded 66 passes, 13 failures and one interruption out of 80.
All 141 consistently passing release checks stayed green. **38 release
failures passed** on this build, 27 bundled, six on containerd and five
on CSI. One defect can affect multiple profiles.
The source-IP test also passed here, after conflicting release results.

The changes cover token permissions, volume ownership, memory-backed
volume limits, denial events, HTTP probes, StatefulSet ordinals and PVC
retention, scheduling gates, unready Pod eviction policy, NetworkPolicy
validation, readiness gates, traffic locality and terminating backends.
Both Service drain cases passed. All six dynamically provisioned CSI
volumes used the `Delete` reclaim policy. Unit coverage also protects
an explicitly requested `Retain` policy.

The named DRA run stalled on 978 and skipped the other six. Individual
diagnostics produced six failures, retained separately in the ledger.
The two interactive CLI checks stalled on stdin again. Terminating the
clients after 156 and 210 seconds produced JUnit failures. The stalls required
operator intervention.

### Targeted follow-ups

At `f0055dcd`, the agent checks driver registration before recording a
new device preparation. It preserves any earlier uncertain RPCs for
cleanup. **Six of seven DRA cases passed** on fresh guests, including
978 and both previously stuck simple claims. A separate run with the
registered example driver passed CDI isolation, restart, reuse and both
unprepare calls. The earlier DRA row retains its original results.

The additional P0 diagnostic
`[sig-auth] ValidatingAdmissionPolicy can restrict access by-node` (181) failed on the release and at `e9088244`.
The API checked individual deletes but missed per-object admission during
collection deletion. At `25422ea4`, the server checks every selected object
before starting deletion and honors dry runs. **The exact upstream case
and all 16 bundled access tests passed** with no skips on Fedora.
The deployed binary had SHA-256
`bfb51510155b4fad140d5d70219a3d9db9e28b687d0118182cd1b4d7f4f938f5`.
Case 181 now runs in `bundled-access`. The release and same-revision
tables above retain their original 197 checks for reproducibility.

### Priorities from the earlier runs

1. **Storage and availability (P0).** The follow-up for 2568 passed.
   Investigate 112 under controlled load.
   The main run allowed an eviction after CPU saturation. A separate
   attempt stalled in cleanup, then passed on retry. API timeouts and
   host-port rejections make that retry insufficient to clear the case.
2. **Runtime isolation (P0).** The containerd path rejects the requested
   SELinux settings before checking subpath ownership (1543). Test with
   a compatible SELinux-enabled runtime and verify the assigned label
   and GID. Keep explicit rejection until the runtime can enforce them.
3. **Data lifecycle and limits (P1).** Correct implicit orphan handling
   for ReplicationController deletion (40) and cross-namespace affinity
   quota matching (64). Recheck both with their current upstream cases.
4. **Operator workflows (P1).** Investigate WebSocket port forwarding
   (227, 231), crun attach stdin (266, 267) and missing HTTPS SRV records
   for a Service backed by multiple EndpointSlices (315).
5. **DRA topology (P1).** Case 982 uses a ResourceSlice with a node
   selector. The current allocator expects a node name. The Pod never
   scheduled, so this result cannot establish a claim-name truncation
   defect. Verify node eligibility and exclusive allocation before
   extending the [node-local profile](../docs/dra.md).

Outside this selection, repeat the UDP Service cases (408, 415), investigate
WatchList failures, and isolate the CSI ReadWriteOncePod event
and default StorageClass assignment cases on the appropriate drivers.
Keep exploratory failures visible until the matching upstream case
has passed on the intended fixture.
