# Kubernetes v1.37.3 cases outside conformance

The release binary lists 3,206 unique specs. Removing the 462
[`[Conformance]` cases](CONFORMANCE.md) leaves **2,744** candidates,
2,380 parallel and 364 serial. Their sorted, newline-terminated names
have SHA-256 `239fa63b35ff8f5c64475ec04cebabc025f5e050c7de5df331d7e3acba1bb258`.
The [runner](../CONTRIBUTING.md#upstream-cases-outside-conformance) checks
that digest against the pinned binary on every named run.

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
| P0 | `bundled-access` | 16 | Node access to Secrets, workload identity or container security restrictions |
| P0 | `bundled-ownership` | 14 | Projected files inaccessible to a non-root user, incorrect volume ownership or missing memory limits |
| P0 | `bundled-policy` | 8 | Invalid port ranges admitted or connectivity persists after a policy change |
| P0 | `bundled-availability` | 19 | Rollout, adoption, eviction or disruption budgets fail to protect a workload |
| P0 | `bundled-storage` | 9 | Incorrect claim retention, deletion protection or binding |
| P0 | `bundled-crd` | 15 | Schema changes block valid operator updates or admit invalid custom resources |
| P0 | `bundled-ordinals` | 4 | Moving the start ordinal leaves the wrong stateful replicas running |
| P0 | `containerd` | 14 | Runtime or CNI changes alter access, permissions, readiness or connectivity |
| P0 | `bundled-drain` | 2 | Terminating but still serving backends cannot drain traffic during replacement |
| P0 | `csi-lifecycle` | 5 | Subpaths, persistence, I/O or dynamic volume cleanup fail with the upstream hostpath driver |
| P0 | `csi` | 3 | Claims disappear while in use or a workload cannot remount several volumes |
| P1 | `bundled-api` | 20 | Operators lose field ownership, quota tracking or garbage collection |
| P1 | `bundled-cli` | 22 | Apply, validation, exec, attach, port forwarding, logs or rollback fail |
| P1 | `bundled-probes` | 8 | Probes overlook failures or restart healthy containers |
| P1 | `bundled-services` | 10 | DNS, source IP, termination connectivity or NodePort lifecycle regress |
| P1 | `bundled-scheduling` | 11 | Jobs, topology, gates, affinity or taints change placement |
| P1 | `bundled-hpa` | 2 | Small ReplicaSets cannot scale up or back down in response to CPU usage |
| P1 | `dra` | 7 | Device claims cannot be allocated, shared or released |

The bundled profile selects 168 names. The other profiles add 29
case/profile combinations. Sixteen repeat bundled scenarios against a
different runtime or storage provider, giving **181 distinct names**
and **197 profile-specific checks**. A CSI result needs the hostpath
provisioner to be the default. A local-path pass cannot establish CSI
coverage. The seven DRA control-plane tests use synthetic devices and
intentionally omit the node plugin. They wait for scheduling, allocation
and release. Use [the example driver](../docs/dra.md) separately to
exercise device preparation, CDI injection, restart and cleanup.

The other 2,563 names remain outside these suites. These include driver
matrices for cloud disks, iSCSI, NFS and local devices, mock CSI drivers,
Windows workloads, disabled features and disruptive operations. Other
cases still need impact and fixture review. Promote cases by checking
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

## Fedora Linux x86_64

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

The selected 197 checks all have release evidence, collected in several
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
Prioritize 181 for the next revision of `bundled-access`. It remains a
separate diagnostic in this comparison to preserve the original selection.

### Next fixes by impact

1. **Storage and availability (P0).** Reproduce the waiting PVC and
   available PV in 2568 before drawing conclusions about PV protection.
   Trace eligibility and binding. Investigate 112 under controlled load.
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
