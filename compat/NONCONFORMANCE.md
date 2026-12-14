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
