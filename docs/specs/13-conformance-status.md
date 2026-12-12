# Spec 13 implementation status

> Links under `target/` refer to local artifacts on the qualification host.
> See [published benchmark results](../../bench/results/) for checked-in reports.

The fixed comparison revision is the final accepted Spec 12 `main` at `5e3332fc440edd86df1f4e0ffa89d8fee2098add`. On Linux arm64 with crun and built-in networking, storage and observability, it passed 419/419 Kubernetes v1.33.13 conformance cases and 85/85 core compatibility cases. The bundled workflow score was 92/100 with all required workflows passing. [Spec 12 qualification](../../target/spec12/final-qualification/release/5e3332fc440edd86df1f4e0ffa89d8fee2098add/qualification.md)

## Implementation coverage

| Piece | Verification |
| --- | --- |
| Runner and reference | The pinned Linux suite passed 462/462 on stock Kubernetes and 436/462 on unchanged litek8s. [Matched baseline](../../bench/results/2026-12-03-spec13-arm64/conformance/matched-baseline/README.md) |
| API schemas and discovery | Upstream v1.37.3 OpenAPI definitions and protobuf, legacy WAL reads, and compatibility with kubectl v1.33.13 and v1.37.3. |
| Controllers and Pod semantics | Concurrent namespace deletion and garbage collection with concurrent Pod status updates. |
| In-place container resize | Three upstream cases, effective cgroup settings, deferred memory reduction, and restart continuity. |
| MutatingAdmissionPolicy | Four upstream cases and live Deployment mutation during PGO training. |
| Trust bundles and Pod certificates | Stable CRUD, projection, application mTLS, and Spec 09 and Substrate regressions. |
| Image-backed volumes | Upstream `Always` pull policy and privileged bind and overlay mount lifecycle. |
| Additional stable APIs | All five stable DRA CRUD cases, `VolumeAttributesClass`, and `StorageVersionMigration`. The separate pinned-driver workflow passed with `--enable-dra`. |
| Live upgrade | Pre-Spec 13 workload process, CRD, and PVC continuity through upgrade and restart. HA recovery verified an acknowledged write and resumed a watch after failover. |
| Bundled footprint | Matched ARM64 PGO API and real-Pod benchmarks. The 1-GiB benchmark with native amd64/KVM remains conditional on hardware availability. [Matched results](../../bench/results/2026-12-03-spec13-arm64/pgo-spec13-release/README.md) |

## ARM64 standard candidate

The two fresh Linux ARM64 clusters at `1e80735971d5f102289ea84c32c147424a2802bb` each passed **462/462** with zero failures, runtime skips, or missing cases. The executable SHA-256 was `088396af24f5ce2badcffbebcb92a60c9a264cfe6bd52acf1dd746dcc4508a1a`. Both three-node clusters used litek8s's built-in API, WAL, scheduler, controllers, networking, DNS, policy and local provisioner. The node agent invoked crun directly. The conformance profile ran without CNI, CRI, CSI, or an external DRA driver. Stable DRA API CRUD cases ran in this profile. [First run](../../target/spec13/arm64-candidate-linux.GqaGM1/conformance-linux/report/summary.md) · [Repeat](../../target/spec13/arm64-candidate-linux.dXCBnn/conformance-linux/report/summary.md) · [Build](../../target/spec13/musl-arm64-incremental.4SObT5/SHA256SUMS)

The preceding build passed once and then scored 461/462 when the Deployment history case hit HTTP 409 deleting its namespace during teardown. The corrected API records the deletion while the controller finishes any concurrent cleanup. It passed all 28 concurrent deletes, 91/91 compatibility cases with kubectl v1.37.3, 57/57 API cases with kubectl v1.33.13, and the 92/100 bundled workflow gate with every required workflow passing. The complete host run passed 1,497 tests with nine skips and added zero Clippy diagnostics relative to the accepted base. [First passing build](../../target/spec13/arm64-candidate-linux.7M5Juo/conformance-linux/report/summary.md) · [Teardown failure](../../target/spec13/arm64-candidate-linux.zoZkoY/conformance-linux/report/summary.md) · [Corrected workflow results](../../target/spec13/workflow-arm64.6neDqP/diagnostics.txt) · [Host suite](../../target/spec13/final-host.D56d8B/nextest.log)

The same ARM64 binary passed the live upgrade, three-node Raft recovery, and Apple silicon `dev up` guest smoke test. Separate profiles passed the pinned DRA driver workflow and the combined CSI, CRI, CNI and APF checks. [Live upgrade](../../target/spec13/upgrade-candidate-arm64.hb4Cpb/result/result.txt) · [Raft recovery](../../target/spec13/ha-recovery-arm64.tEmpeG/results/raft-recovery.json) · [macOS smoke](../../target/spec13/mac-dev-smoke.Jodyan/exit) · [DRA driver](../../target/spec13/dra-arm64.2fAziJ/workflow.log) · [Combined integration result](../../target/spec13/integrations-arm64.pCvDcT/combined.json) · [APF under load](../../target/spec13/integrations-arm64.pCvDcT/apf.json)

## ARM64 resource benchmarks

The benchmark-only revision `f314dab` uses the five-role fixture from `main` at `5584567`. The integrated arm64 PGO build trains its crun shim, worker, Raft follower, single node and Raft leader on Ubuntu 24.04 with Rust 1.90.0 and static musl. The same release flags produce a stripped **44,655,416-byte (42.59 MiB)** executable. The resource comparison runs the accepted pre-Spec 13 source and integrated Spec 13 source through the same five-role benchmark with PGO enabled on both. [Raw and merged profiles](../../target/spec13/pgo-five-role-arm64.K7VfiG/SHA256SUMS)

The earlier pre-Spec 12 and pre-Spec 13 PGO archives used GNU linking and an earlier Kubernetes workload. Their memory results supply historical context. Compare PSS and performance using the new matched trials. [Historical PGO results](../../target/spec13/release-plots-arm64.ONchhv/pgo-history.md)

The 30 matched trials compared PGO builds of `5e3332fc` and `1e807359`.
All steady Service probes passed. Median idle PSS rose by 0.64–1.23 MiB
across the four server and worker roles. Single-node idle and peak PSS
were 23.32 to 24.46 MiB and 25.83 to 27.26 MiB, respectively. Median Pod
LIST p99 improved in the single-node and leader samples and rose by
0.94 ms in the follower sample. The follower p99 ranges were 3.64–5.58
ms before and 4.01–15.31 ms after. Median leader failover improved from
5.67 to 5.09 seconds. The stripped executable grew by 589,856 bytes
(1.34%). [Matched trials and figures](../../bench/results/2026-12-03-spec13-arm64/pgo-before-after/README.md)

The optimized binary passed 91/91 modern client cases and 57/57 legacy
API cases. Its bundled workflow score was 92/100 with HPA disabled and
100/100 with `--hpa-controller=builtin`. Both profiles passed every
required workflow. The same binary passed live upgrade, macOS dev guest
smoke, the pinned DRA driver workflow, combined CSI/CRI/CNI and APF, and
the bundled 512 MiB functional checks on both CPU shapes. Two fresh
ARM64 clusters each passed 462/462 Kubernetes v1.37.3 cases with zero
failures, runtime skips, or missing cases.
[PGO conformance records](../../bench/results/2026-12-03-spec13-arm64/conformance/benchmark-pgo/README.md) ·
[Workflow scorecards](../../bench/results/2026-12-03-spec13-arm64/workflows/README.md) ·
[Upgrade](../../target/spec13/pgo-arm64-smoke.f7GXNP/upgrade/result.txt) ·
[macOS and upgrade results](../../target/spec13/pgo-arm64-smoke.f7GXNP/stages.txt) ·
[External integration results](../../target/spec13/pgo-arm64-integrations.3g6N46/stages.txt) ·
[Release qualification log](../../target/spec13/qualify-pgo-arm64.eKHOXA/stages.txt)

## Integration with the musl release workflow

The `393af29f` ARM64 release profile used the shared `dev/cargo` build
and the pinned Alpine Rust 1.90 image. The native Linux test rerun found
two mock registry tar headers without numeric owners. Setting UID and
GID in the test helper restored the full Linux pass. Replaying the
release workflow produced the same checksum for the executable and
the copy extracted from its package. [Rust tests](../../target/spec13/linux-musl-merge-fixed.sOYAdI/tests.log) · [Release replay](../../target/spec13/merged-release-replay.L1kyjg/build.log)

The three-node standard run for that revision exposed a race in
`Garbage collector should not be blocked by dependency circle`. The
write log shows that the first Pod was deleted and the other two
survived until the test deleted the namespace. Injecting a concurrent
status write reproduced the lost garbage-collection request. Revision
`ba5fb2c5` retries the dependent using its current owner references and
preserves it when a live owner is added concurrently. [Pod write history](../../target/spec13/arm64-merged-stock-linux.9URbE1/gc-cycle-wal.txt) · [Before](../../target/spec13/gc-conflict-before.3Xw5ll/test.log) · [After](../../target/spec13/gc-conflict-final.p8PQZH/test.log)

The corrected source passed 1,498 macOS tests and 1,505 native Linux
tests. Nine macOS cases and eleven Linux cases were skipped or ignored.
The refreshed ARM64 PGO package contains the 44,852,016-byte executable
with SHA-256 `4672ffdef018672e623ba38e601dc8cf2bc51cfda0288630f5d657a13849a276`.
The companion from the same linker inputs is 66,028,608 bytes with
symbols. [macOS tests](../../target/spec13/host-gc-final.wrm96u/nextest.log) · [Linux tests](../../target/spec13/linux-musl-gc-final.MGR8Oc/tests.log) · [Build and package sizes](../../target/spec13/merged-pgo-package.copjWw/sizes.txt) · [Release profile](../../pgo/README.md)

ARM64 release qualification uses the PGO executable. The corrected
standard run passed all 433 parallel cases and was stopped during serial
execution when the release gate moved to PGO. The PGO executable passed
the garbage-collection cycle case and both scheduler preemption cases
in a focused run on a fresh cluster. [Interrupted standard report](../../target/spec13/arm64-merged-stock-linux.WTIKcU/conformance-linux/report/summary.md) · [PGO diagnostic](../../target/spec13/arm64-pgo-focused.mGKlcm/conformance-linux/report/summary.md)

Two fresh clusters at `ba5fb2c5` passed 462/462 with the packaged PGO
executable. The same binary passed the compatibility, upgrade, macOS
guest and integration checks. The paired real-Pod and in-process API
benchmarks isolate the Spec 13 change before merging Spec 14.
[Full ARM64 PGO results](../../bench/results/2026-12-03-spec13-arm64/conformance/spec13-pgo/README.md) · [Matched PGO comparisons](../../bench/results/2026-12-03-spec13-arm64/pgo-spec13-release/README.md)

## Release candidate after review

Source revision `0489493bb0c95c02f4c873862f5eea6c5361286b` includes Spec 14
and all seven Astra review fixes. API-only DRA claims survive restart
while legacy reservations retain deletion protection. Pod admission
checks apply to the effective mutated object. Ordinary container restarts
continue while a resize is pending, and a dependent memory increase
waits for the necessary decreases. EndpointSlice relabeling refreshes
the previous Service after WAL replay. The conformance driver requires
complete reports, and the release job checks the ARM64 profile and the
qualified executable's SHA-256 before packaging.

Both fresh ARM64 PGO clusters passed **462/462** with zero failures,
skips, or missing cases. The suites took 48m 07s and 47m 54s. Each used
three nodes, direct crun, and litek8s's built-in networking, DNS, policy,
and local storage with the default feature settings.
[First run](../../bench/results/2026-12-03-spec13-arm64/conformance/final-release/arm64-first/summary.md) · [Repeat](../../bench/results/2026-12-03-spec13-arm64/conformance/final-release/arm64-repeat/summary.md)

The Linux AMD64 release also passed **462/462** in 53m 17s with zero
failures, skips, or missing cases. The AMD64 cluster used QEMU TCG for
functional coverage. The historical 1-GiB footprint benchmark still
requires native AMD64 KVM hardware.
[Final conformance reports](../../bench/results/2026-12-03-spec13-arm64/conformance/final-release/README.md)

The combined candidate passed 1,522 macOS Rust tests with nine skips,
1,529 native Linux Rust tests with eleven ignored tests, and 48 offline
fixture tests. The release bundle contains the 46,359,488-byte ARM64
PGO executable with SHA-256 `f42ca3ac17da8d8be2da8db9fee0111d9746e6e13dd55a2a98209c6f25b93962`.
Its same-link companion with symbols is 67,906,472 bytes. The five
training roles exercised live resize and mutating admission policy.
[macOS tests](../../target/spec13/final-combined-host.c51zAk/nextest.log) · [Linux tests](../../target/spec13/final-combined-linux.43NESG/tests.log) · [Fixture tests](../../target/spec13/final-combined-host.c51zAk/fixtures.log) · [Executable sizes and digests](../../bench/results/2026-12-03-spec13-arm64/conformance/final-release/arm64-release-sizes.txt)

An independent rebuild with the pinned release image and checked-in PGO
inputs reproduced the executable checksum, including the copy extracted
from the package. The exact PGO build passed 91 modern compatibility
cases, 57 legacy cases, all required bundled workflows at 92/100, and
the pinned DRA driver workflow. It also passed the CSI, CRI, CNI, and
APF checks, the pre-Spec 13 live upgrade, and the signed macOS guest
smoke test. The two optional HPA workflow cases
require `--hpa-controller=builtin`.
[Release replay](../../target/spec13/final-release-replay-arm64.WWTWp4/build.log) · [Compatibility and workflows](../../target/spec13/workflow-arm64.fgtEya/diagnostics.txt) · [Qualification stages](../../target/spec13/combined-qualification-arm64.PRBX9M/stages.txt)

The combined release completed three matched PGO workload pairs against
the fixed pre-Spec 13 baseline. Median idle PSS rose by 2.30 MiB and
sampled peak PSS rose by 2.05 MiB. Median idle CPU and Pod LIST p99 were
within the baseline ranges, and all 924 steady Service probes passed.
[Combined release benchmarks](../../bench/results/2026-12-03-spec13-arm64/pgo-final-release/README.md)

## Initial baseline checks

- The released v1.37.3 test binary and the pinned conformance YAML have the same 462 distinct full names after normalizing whitespace. The binary lists 433 parallel and 29 serial cases. Twenty-two names carry a minimum kubelet version above the unchanged litek8s metadata. The lab-only revision `2c284193821a814a2e4063287fd022a801abfa29` changes server and node version reporting to `v1.37.3+litek8s`. [Inventory check](../../target/spec13/input/inventory-check.txt) · [Version-gated names](../../target/spec13/input/inventory-name-delta.json)
- The unchanged API server passed all 57 L0–L1 cases with both kubectl v1.33.13 and v1.37.3 on macOS arm64 with an isolated data directory and no node agent. The host test run on the base reported a Raft recovery test race while reading the first published metrics. All 1,451 host tests passed with nine skips after the test waited for the expected Raft log index on `3f9a31508e3fd24f557b36cc45a5b81ca5379ec2`. [Legacy kubectl](../../target/spec13/api-baseline.P0oIJU/corpus-1.33/summary.md) · [v1.37.3 kubectl](../../target/spec13/api-baseline.P0oIJU/corpus-1.37/summary.md) · [Initial host tests](../../target/spec13/host-baseline-nextest.log) · [Rerun](../../target/spec13/host-baseline-metrics-sync-nextest.log)
- The v1.37.3 projected Pod certificate conformance fixtures request `ECDSAP256`. The current bundled `apiserver` CLI defaults to RBAC. Record the authorization mode when testing resize. [Upstream certificate fixture](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/auth/projected_podcertificate.go) · [CLI defaults](../../src/cli.rs)
- The initial three-node amd64/TCG runs were interrupted before either report phase finished when qualification moved to arm64. Their raw logs retain individual failures. The incomplete reports supply no full-suite score. [Reference fixture](../../bench/node/spec12-upstream/v1.37.3/README.md) · [Binary checksums](../../target/spec13/amd64-build.NUCtvW/SHA256SUMS) · [Unchanged amd64 log](../../target/spec13/unchanged.sKf0ML/conformance/parallel/e2e.log)
- The arm64 baseline uses three 4 GiB guests with two vCPUs each on HVF. Both bundled binaries use the pinned Alpine Rust 1.90.0 toolchain and static musl release flags. All three fixtures use the same stock Ubuntu snapshot. [ARM64 unchanged build](../../target/spec13/musl-unchanged-arm64.rbbnbg/SHA256SUMS) · [Unchanged run](../../target/spec13/arm64-unchanged.iehPK2/conformance/run.json) · [Stock run](../../target/spec13/arm64-reference.5o0MRC/conformance/run.json) · [Version-only lab run](../../target/spec13/arm64-lab.kTyfZT/conformance/run.json)
- The full unchanged arm64 run at `5e3332f` used the Darwin arm64 client and accounted for all 462 distinct cases across the two phases. Its 27 failures include stable DRA, admission, certificate and storage APIs, namespace deletion, Pod generation and resize, projected trust bundles, image volume mounting, Service routing, conflicting Pod deletion, and DaemonSet history matching. The stock run reproduced CPU quota assertions caused by constants compiled for the Darwin client. The [Linux driver](13-kubernetes-1.37-conformance.md#linux-conformance-driver) runs the pinned Linux binaries in a guest on the fixture LAN. [Unchanged report and failure names](../../target/spec13/arm64-unchanged.iehPK2/conformance/summary.md)
- The Linux-client rerun of the unchanged arm64 artifact passed 436/462. It reproduced 26 of the 27 failures from the Darwin-client run. The additional Darwin outcome was the intermittent failed-Pod deletion case. The stock Linux-client run passed all 462 cases, and both runs of `1e80735` passed every failure reproduced on unchanged litek8s. [Matched Linux-client baseline](../../target/spec13/arm64-linux-baseline-failures.md) · [Unchanged Linux report](../../target/spec13/arm64-unchanged-linux.oJlAlY/conformance-linux/report/summary.md)
- The first integrated host run through the storage, admission, image volume, and Pod generation changes passed 1,477 tests with nine skips. A test-only retry fixed an occupied loopback port in the proxy fixture. [Host results](../../target/spec13/integration-status-and-proxy-nextest.log)
- The ARM64 GNU lab at `960c2aabf02c3ce144a2538dd124d656f74a748c` passed all 13 selected upstream cases with v1.37.3 metadata, crun, bundled networking, and seed 137003. The host suite through resize, stable DRA, and EndpointSlice routing passed 1,494 tests with nine skips. The runner, VM fixture, upgrade, and footprint scripts passed 48 offline tests. [ARM64 lab results](../../target/spec13/arm64-focused.7DQRcT/conformance/summary.md) · [Integrated host results](../../target/spec13/integration-resize-dra-slices-nextest.log)
- The integrated API passed all 57 L0–L1 cases with each of kubectl v1.33.13 and v1.37.3. Clippy at `3190aa1` reported the same 146 distinct diagnostics as the fixed base when matched by file, lint code, and message. [Legacy kubectl](../../target/spec13/integrated-api.Ver6xP/corpus-1.33/summary.md) · [v1.37.3 kubectl](../../target/spec13/integrated-api.Ver6xP/corpus-1.37/summary.md) · [Clippy diagnostics](../../target/spec13/integration-3190aa1-clippy.jsonl)
- The integrated arm64 musl lab at `f9a7737a9f726b8e2cf47578ab1b1d6f85274da9` passed 40 of 43 selected upstream cases, including all 17 certificate cases, stable DRA CRUD, and both selectorless Service routing cases. The three resize cases failed because the crun runtime wrapper omitted the resize operations. The correction at `c76c542` passed all 1,494 host tests with nine skips. [Focused arm64 results](../../target/spec13/integrated-arm64.d63lID/conformance/summary.md) · [Host regression results](../../target/spec13/integration-c76c542-nextest.log)
- The ARM64 resize fixture passed its cgroup readings, deferred memory reduction, `RestartContainer`, and identity checks through agent restart at `e7d84338`. The Linux e2e driver passed two of the three upstream resize cases. The multi-container case exposed a CPU weight decrease when adding the first CPU request. `999a7e9` sets the minimum shares at startup. The native Linux library suite passed 1,413 tests with eleven skips. The privileged image volume bind and overlay lifecycle test passed separately. [Linux resize report](../../target/spec13/resize-linux-arm64.r4jl54/conformance-linux/report/summary.md) · [Live cgroup verification](../../target/spec13/resize-linux-arm64.r4jl54/verify-resize.log) · [Native library tests](../../target/spec13/integration-e7d84338-linux-library-native.log) · [Mount lifecycle test](../../target/spec13/integration-e7d84338-linux-library.log)
- The unchanged baseline exposed a Pod deletion race with a status write and a DaemonSet history mismatch caused by v1.37 omitting a zero creation timestamp. The fixes at `5b9b7ba` and `afd15d1` retain the original Pod UID through a retry and reuse older revision records without changing their revision number. [Failure details](../../target/spec13/arm64-unchanged.iehPK2/conformance/summary.md)
- The arm64 musl build at `267539bc7e7cbc15b52cbc9e3b1c9e845bd31c8a` passed all three resize cases and the concurrent Pod deletion case with the pinned Linux client. The live upgrade check from `5e3332f` passed with the same arm64 binary. The integrated host suite through the history normalization passed 1,496 tests with nine skips. [Focused results](../../target/spec13/feature-fixes-arm64.oV5UL2/conformance-linux/report/summary.md) · [Upgrade result](../../target/spec13/upgrade-arm64.sZ9jcU/evidence/result.txt) · [Host suite](../../target/spec13/integration-controller-history-nextest.log)
- The unchanged baseline reproduced a routing failure for a selectorless Service with one named port in each of two EndpointSlices. The agent feed now follows slice creation, relabeling, and deletion. The proxy matches each backend by name and protocol. [Upstream assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/endpointslice.go#L570) · [Network change](../../src/kube/agent/hub.rs)
- The 512 MiB ARM64/HVF discovery trials used the retained plain `5e3332f` GNU build and Ubuntu 24.04 with an attached ext4 disk. Each shape completed two workload cycles without OOM kills, including the PVC checksum after Pod replacement and service restart. At one and two vCPUs, idle orchestrator PSS was 31.5 and 31.9 MiB, and minimum sampled `MemAvailable` was 274.6 and 248.1 MiB. These trials used 20-second idle windows and supply discovery evidence for matched trials. [One vCPU](../../target/spec13/small-host-arm64/discovery-1cpu-backing/result.json) · [Two vCPUs](../../target/spec13/small-host-arm64/discovery-2cpu-backing/result.json)
- Every failure from the unchanged 462-case arm64 run passed a focused retest on either `f9a7737` or `7705bf3`. The latter also passed the live resize restart checks, the pinned DRA driver workflow, and the macOS `dev up` smoke test with a Linux arm64 guest. The dev smoke covered rollout, Service DNS and ClusterIP traffic, port forwarding, and PVC continuity across Pod replacement. [Retests by spec](../../target/spec13/arm64-baseline-failure-retests.md) · [DRA workflow](../../target/spec13/dra-arm64.cCETee/workflow.log) · [macOS smoke evidence](../../target/spec13/mac-dev-smoke.D0vP3j/exit)

## Evidence to retain

Update each row with the tested and merged revisions, profile, tests and benchmark results, review status, and the next pending check. Keep the pinned version, exact commands, build settings, and report links with each result.

For the release, link the full conformance, compatibility, workflow, and upgrade results, the raw resource trials and LLVM profiles, and the matched graphs for the pre-Spec 13 and integrated v1.37 PGO builds. [Release measurements and gates](13-kubernetes-1.37-conformance.md#final-pgo-and-before-and-after-measurements)
