# Spec 14 implementation status

**December 3, 2026.** Spec 14 was developed on `spec14/security-hardening`,
based on `48377ee3` and updated with `main` through `84fa782a`.
The final product changes are recorded through `30949bd8`.

[Spec 14](14-security-hardening.md) · [Spec 12 baseline evidence](12-workflow-status.md)

## Status by piece

| Piece | Candidate behavior | Work and evidence still needed |
| --- | --- | --- |
| 1. Private agent authorization | Worker lookups are scoped to the current Node and assigned Pod UID. Projected tokens use the declared ServiceAccount, audience and lifetime. Legacy lookups derive scope from an active workload. Denial audits are bounded metadata. | Extend mixed-version qualification to worker replacement during failover. |
| 2. Configurable API transport and authenticated dev | Verified HTTPS is the default. The explicit HTTP override emits a Kubernetes Warning. Both dev profiles boot a two-node cluster and keep the data across profile switches. | Qualify forwarded and upgraded request paths against external frontends. |
| 3. Untrusted workloads and Pod Security | Scheduler and agent require the built-in IPv4 crun guard. Pod Security supports warn, audit and version labels. Fresh systemd-installed clusters persist Baseline as a cluster-wide default. Existing clusters retain their policy at upgrade. | Qualify NodePort for guarded workloads and complete upstream policy parity and the external runtime, CNI and dual-stack matrix. |
| 4. Security warnings | An authenticated status endpoint, startup logs, Kubernetes Warning Events and a TUI indication expose active settings. Embedded Raft members and external-etcd frontends have status entries. | Check the rendered Headlamp view and warning expiry and rediscovery after restart. |
| 5. Kubernetes-facing authentication and authorization | Node HTTP access covers assigned objects, Pod collections scoped to the current Node, its own Lease, delegated token and subject reviews, and guarded status writes. Structured JWT issuer configuration includes CEL mapping, audience checks and atomic reload. | Compare the broader Node and NodeRestriction behavior and list/watch cases against the pinned upstream reference. Rehearse aggregation during CA rotation. |
| 6. Enrollment, peer and administrator credentials | Routine admin certificates last seven days. Local recovery lasts one hour. Fresh clusters use a separate human client CA. Operators can overlap external client CAs and revoke individual client certificates through a shared ConfigMap. Workers can enroll with a short-lived token scoped to their name and reconnect with a revocable per-node password that they renew automatically. Embedded Raft has staged mTLS, scoped certificate-bound server invitations, and authenticated membership removal. Built-in administrator CA rotation stages overlapping trust before switching issuers. | Exercise worker renewal and revocation across frontends. |
| 7. Metrics and Docker socket access | Kubelet serving certificates and endpoint-specific RBAC protect metrics and pod reads. The explicit Docker socket is published with owner or trusted-group access. A distinct summary socket exposes read-only container and engine information. | Qualify automatic serving certificate renewal over its full lifetime. |
| 8. Audit defaults and encryption status | Fresh systemd installs use bounded metadata auditing. Security status exposes sink health and the effective Secret write policy. | Exercise different Secret write policies during a permitted HA rollout. |
| 9. macOS signing and notarization | Release workflow supports Developer ID signing, notarizing and stapling a signed installer, then hashing and attesting the final artifacts. The locally built installer payload preserved the executable signature and bundled guest. | Provision release credentials. Verify Gatekeeper and run `dev up` from a notarized installer. |

## Qualification evidence

[Paired ARM64 measurements and raw samples](../../bench/results/2026-12-03-spec14-arm64/README.md)

- The native ARM64 macOS test suite at `0fa0a2f5` passed all 1,382 library
  unit tests, 77 integration tests, and the binary unit test. Nine
  platform-specific or live tests were ignored. The log is
  `/tmp/litek8s-spec14-test-current.log` on the implementation host.
- On a disposable Ubuntu ARM64 VM with crun 1.14.1 and two rootless dev
  nodes, both dev profiles reached Ready. The secure profile used an
  owner-only host kubeconfig and a working Docker socket. Verified
  standalone defaults, warning activation in status and Events, and
  clearing after restoring secure settings. See
  `/private/tmp/litek8s-spec14-linux-v3.log`.
- The same Linux fixture passed all 57 L0 and L1 compatibility cases
  with kubectl v1.37.3. See `/private/tmp/litek8s-spec14-compat.log`.
- A disposable rootful Linux/crun server passed verified kubelet
  certificate checks, anonymous health, authorized resource scrapes,
  denied pod reads and built-in `kubectl top nodes`. See
  `/private/tmp/litek8s-spec14-metrics.log`.
- The Linux fixture checked the Docker group socket, denial for an unrelated
  user, restart and the bounded read-only summary socket. See
  `/private/tmp/litek8s-spec14-docker-smoke.log`.
- An ad-hoc signed Apple silicon checkout build booted a rebuilt Alpine
  guest in both profiles with two Ready nodes. The secure profile passed
  authenticated kubectl and Docker socket checks. The compatibility
  profile returned the HTTP Warning. See `macos-profiles.log` in the
  disposable fixture directory.
- At `43b07ca4`, a macOS installer package built with an ad-hoc signed
  executable carried the documentation under `share/litek8s`. The
  locally expanded package contained the same executable and guest assets
  as the release archive. The bundled executable started an authenticated
  dev cluster with two Ready nodes from the extracted payload. See
  `/tmp/litek8s-spec14-macos-scoped-43b07ca4.log`.
- The qualification host used isolated `LITEK8S_HOME` directories.
  The Linux VM used 6 GiB RAM and six vCPUs. During rootless dev smoke
  tests, Ubuntu's AppArmor unprivileged user namespace restriction was
  temporarily disabled and restored afterward.
- The pinned v1.33.13 conformance run against `fd9bbb76` passed 418 of 419
  selected tests. Namespace deletion in a Downward API case returned a
  conflict during cleanup. `f8734b4a` removes cross-namespace lock contention
  from deletion. The focused rerun on `059c0efa` passed all 17 selected cases,
  including the case that had failed. See
  `/private/tmp/litek8s-spec14-conformance-release.log` and
  `/private/tmp/litek8s-spec14-conformance-focused.log`.
- The three-node Spec 12 bundled workflow at `1bcc8859` scored 92/100 and
  passed all required cases. The default bundled profile disables HPA and
  omitted those eight points. All 85 L0–L3 compatibility cases passed.
  See `/private/tmp/litek8s-spec14-spec12-workflow.log` and `coverage.md`
  under `spec12-workflow/workflows` in the disposable fixture directory.
- The two-node install harness at `7da36fe4` passed fresh systemd install,
  verified readiness, worker reconnect after service reinstall, workload
  traffic across both nodes, restart, reboot and agent purge. The fixture
  used alternate ports and retained HTTPS when rewriting the local tunnel
  address. See `install-e2e.log` in the disposable fixture directory.
- A standalone WAL upgraded from `48377ee3` to `7da36fe4` while `--allow-http`
  preserved the existing plaintext client and returned the HTTP Warning.
  After removing the flag and restarting, verified HTTPS still read the
  stored ConfigMap and the plaintext connection was rejected. See
  `spec14-http-upgrade.log` in the disposable fixture directory.
- Stock Metrics Server v0.8.1 at `7da36fe4` scraped the bundled kubelet and
  served `kubectl top nodes` through the aggregation layer. Its kubelet
  scrape used the published serving CA. The APIService used a verified
  separate CA for the Metrics Server Service. See `stock-metrics.log`
  under `metrics-stock` in the disposable fixture directory.
- The single-node PGO workload harness ran three plain-release pairs on its
  standard 2 GiB, two-vCPU Linux VM, comparing `48377ee3` with `1bcc8859`.
  Median idle PSS was 35.957 and 37.453 MiB. Idle CPU was 0.036% and
  0.042% of one core. Pod LIST p99 was 0.820 and 0.727 ms. All 948 Service
  probes passed. See `spec14-pgo-paired-report.md` in the disposable fixture
  directory. Alternate SSH and LAN ports allowed another fixture to continue.
- The first paired API benchmark compared `48377ee3` with `4da987c8`.
  PATCH p99 exceeded the regression threshold in all three pairs on a host
  where the harness reported high load. The median write-to-watch p99 was
  0.203 and 0.182 ms. See `/private/tmp/litek8s-spec14-api-perf.log`.
- The paired API rerun compared `48377ee3` with `675d2a66`. The runner
  found zero scenarios that exceeded the regression threshold in all
  three pairs. Median PATCH p99 was 5.057 and 4.231 ms, and write-to-watch
  p99 was 0.420 and 0.280 ms. The host reported high load. See
  `/private/tmp/litek8s-spec14-api-perf-reviewed.log`.

- The embedded Raft peer rollout at `72270a19` exercised three RBAC
  frontends with verified HTTPS. It passed follower writes in each
  migration phase, rejection of the shared token on the Kubernetes API,
  leader failover, authenticated removal, replacement enrollment and
  rejection of enrollment for a retired peer. See
  `/tmp/litek8s-spec14-peer-rbac.log`.

- Real etcd v3.6.5 verified staged overlap and retirement at `6401e956`.
  The rotated standalone server converted to multi-server mode, a fresh
  frontend rejected the retired administrator certificate, and an existing
  ServiceAccount token worked through both frontends. See
  `/tmp/litek8s-spec14-real-etcd-ca.log`.
- A real etcd v3.6.5 run at `cbb1618c` exposed a plaintext HTTP override
  only on the frontend where it was enabled. The API published a standard
  Warning Event and showed the same frontend as unavailable after its
  heartbeat expired. See `/tmp/litek8s-spec14-real-etcd-status-cbb.log`.

- The integrated candidate at `8d986f01` passed 1,386 Rust library tests,
  78 integration tests and the binary unit test on ARM64 macOS. Nine tests
  were ignored. See `/tmp/litek8s-spec14-integrated-8d986f01.log`.
- At `8d986f01`, real etcd retained the live frontend reports with 260
  expired addresses in the shared catalog. The fixture also passed the
  standalone-to-multi-server client CA rotation checks and Warning Event
  checks. See `/tmp/litek8s-spec14-real-etcd-8d986f01-2.log`.
- At `8d986f01`, the stock Headlamp v0.46.0 container on ARM64 crun
  returned the `PlaintextHttpEnabled` Warning Event through its Kubernetes
  proxy. A ServiceAccount with the `litek8s:security-events` Role could read
  it. A ServiceAccount without the role received 403. See
  `/tmp/litek8s-spec14-headlamp-stock-8d986f01.log`.
- Three embedded Raft frontends at `8d986f01` rolled through client CA
  overlap, activation and retirement. The old client certificate was
  rejected on all frontends after retirement. An existing ServiceAccount
  token continued to work. Revoking a separate client certificate through
  the shared ConfigMap took effect on all three frontends. See
  `/tmp/litek8s-spec14-raft-human-ca-8d986f01.log`.
- The API benchmark compared `48377ee3` and `8d986f01` across three pairs.
  No scenario exceeded the 20% regression threshold in all three pairs.
  Median write-to-watch p99 was 0.161 and 0.181 ms. The runner reported
  high host load and marked the checkout dirty. The log is
  `/tmp/litek8s-spec14-api-perf-8d986f01.log`.
- The repeat API benchmark used a clean checkout at `fe1b0305`, with the
  same application code, and the same base. No scenario exceeded the 20%
  threshold in every pair. Write-to-watch p99 was 0.169 and 0.158 ms and
  selective LIST p99 was 10.428 and 10.612 ms. The runner still reported
  host load warnings, with lower load than the first run. See the
  [paired report](../../bench/results/2026-12-03-spec14-arm64/api/clean/report.md).
- The same revisions ran three pairs of the single-node PGO workload on
  the standard 2 GiB, two-vCPU VM. Both plain-release binaries were stripped
  static musl builds. Idle PSS was 33.137 and 33.914 MiB, idle CPU was
  0.052% and 0.050% of one core, and Pod LIST p99 was 0.653 and 1.425 ms.
  All 960 Service probes passed. The matched binaries, checksums and raw
  results are in `pgo-final/musl` in the disposable fixture directory. An
  earlier run used different linkage across revisions and was superseded
  by this comparison.
- A serial debug-build measurement at `8d986f01` used a verified client
  certificate and 300 requests per keep-alive case. Median request time
  was 0.205 ms with permissive authorization, 0.208 ms with RBAC, and
  0.409 ms with RBAC and metadata audit. The median with a full TLS
  connection per request was 2.216 ms over 100 requests. The plaintext
  override added a 99-byte Warning header. See
  `/tmp/litek8s-spec14-api-security-cost.log`.
- On the same Ubuntu fixture, both the candidate and pre-Spec 14 static
  musl builds hit `EINVAL` making `/run/netns` shared in the rootless dev
  setup. The candidate's worker completed authenticated enrollment before
  the mount failed. The matching control is recorded in
  `/tmp/litek8s-spec14-musl-rootless-baseline.log`.
- The full pinned Kubernetes v1.33.13 suite at `8d986f01` passed all 419
  selected cases on the standard rootful three-node ARM64 crun fixture.
  Both parallel and serial runs exited successfully. The
  [result summary](../../bench/results/2026-12-03-spec14-arm64/conformance.md)
  covers the 390 parallel and 29 serial cases. JUnit data is under
  `conformance-host/results` in the disposable fixture directory.
- The three-node Spec 12 bundled workflow at `8d986f01` scored 92/100
  and passed all required cases and all 85 L0–L3 compatibility cases.
  The profile disables HPA and omitted those eight optional points. The
  clients were kubectl v1.33.13 and Helm v3.18.6. See
  `/tmp/litek8s-spec14-spec12-workflow-8d986f01.log` and `coverage.md` under
  `spec12-workflow-final/workflows` in the disposable fixture directory.
- On the standard PGO Linux/crun VM, `8d986f01` verified opt-in baseline
  rejection on dry-run and versioned Pod Security warnings and audit. A
  Pod in an untrusted namespace remained unassigned until a node advertised
  its guard. DNS and explicitly permitted Service traffic worked, and a
  connection from a separate namespace was blocked. See
  `/tmp/litek8s-spec14-isolation-8d986f01-5.log`.
- A separate PGO VM check at `8d986f01` made the policy application
  command fail inside the fixture. The agent marked the running Pod
  `WorkloadGuardUnavailable`, stopped its crun container, and started a
  fresh guarded Pod after policy application recovered. See
  `/tmp/litek8s-spec14-running-guard-8d986f01-2.log`.
- All 85 L0–L3 compatibility cases passed on the bundled three-node ARM64
  fixture with `--pod-security-baseline` enabled at `8d986f01`. See
  `/tmp/litek8s-spec14-baseline-policy-e7cf2b96.log`.
- The [full Kubernetes v1.33.13 conformance suite with Baseline enabled](../../bench/results/2026-12-03-spec14-arm64/conformance-baseline.md)
  passed all 419 cases at `8d986f01`. The explicit flag exercised the same
  Pod admission policy that fresh systemd installs now select. Separate
  installed-cluster checks verified how that choice is recorded and shared.
- With `--pod-security-baseline` enabled, the same three-node profile
  scored 92/100 and passed every required Spec 12 workflow. The profile
  disabled HPA and omitted its eight optional points. See
  `/tmp/litek8s-spec14-baseline-workflow-8d986f01.log`.
- Installer policy changes through `30949bd8` passed 1,467 Rust tests
  with nine ignored. The tests cover WAL restarts, the existing cluster
  policy at upgrade, and the choice recorded by the creator of an
  external-etcd cluster. See
  `/tmp/litek8s-spec14-installer-baseline-tests-final.log`.
- The standard two-node Linux installer fixture at `a800f34f` verified
  that a fresh systemd install reports Baseline. A host-network Pod was
  rejected in `default` and accepted in an explicitly privileged namespace
  on server dry-run. The fixture also passed workload traffic, agent
  reinstall, service restarts, VM reboots and agent purge. See
  `/tmp/litek8s-spec14-installer-baseline-systemd.log`.
- Three embedded Raft frontends shared the installed Baseline default.
  Both surviving members enforced it after the leader stopped. A real
  etcd v3.6.5 fixture verified that a directly started frontend inherited
  the policy and enforced it after taking over as writer. That check also
  passed with the optimized native binary and its default stack. See
  `/tmp/litek8s-spec14-installer-baseline-raft-final.log` and
  `/tmp/litek8s-spec14-installer-baseline-etcd-release.log`.
- The three-node inline CSI fixture at `8d986f01` used the stock hostpath
  provider. It checked lifecycle and secret wiring, separate volumes,
  read-only publication, recovery across a worker restart, and ordinary
  teardown with recreation under the same Pod name. See
  `/tmp/litek8s-spec14-csi-inline-8d986f01.log`.
- The stock hostpath provider at `8d986f01` also passed persistent CSI
  registration, topology, attach recovery, static rebinding, Retain and
  Delete reclaim behavior, and `ReadWriteOncePod` handoff. See
  `/tmp/litek8s-spec14-csi-persistent-8d986f01.log`.
- The real CSI expansion fixture at `8d986f01` interrupted node expansion
  with a worker restart and retried it successfully. The PV and PVC grew
  to 128 MiB, the mounted filesystem grew, and the writer preserved data
  and kept progressing. See `/tmp/litek8s-spec14-csi-expansion-8d986f01.log`.
- The three-node upgrade fixture rolled an existing WAL deployment from
  `48377ee3` to `8d986f01` and back. It deployed fresh Pods on both workers
  after each stage, including while the API server and workers ran different
  revisions. Node UIDs and the stored ConfigMap survived. Projected tokens,
  DNS and Pod log streaming worked throughout. See
  `/tmp/litek8s-spec14-rolling-8d986f01.log`.
- A standalone WAL smoke at `8d986f01` on the PGO VM verified that the
  default audit sink used mode `0600` and recorded only metadata for Secret
  and token requests. The status endpoint distinguished plaintext writes,
  encrypted writes permitting plaintext reads, and encrypted-only reads.
  The original Secret remained readable after each restart. See
  `/tmp/litek8s-spec14-audit-wal-8d986f01-2.log`.
- On the same build and PGO VM, a custom metadata policy with a 1 MiB
  rotation limit retained two backups, with all files at mode `0600`.
  When the fixture prevented rotation, the status endpoint reported
  `AuditSinkUnhealthy` and authorized requests continued to work. See
  `/tmp/litek8s-spec14-audit-rotation-8d986f01-2.log`.
- The bundled DRA fixture at `8d986f01` passed inventory publication,
  allocation, contention, per-container CDI visibility, agent, server and
  driver restarts, and claim cleanup. It used the unmodified upstream
  v0.1.0 source compiled for Linux ARM64 using the documented Go version,
  then served as a digest-pinned image from a verified local registry.
  See `/tmp/litek8s-spec14-dra-native-build.log` and
  `/tmp/litek8s-spec14-dra-8d986f01.log`.
- The two-node CRI workflow at `8d986f01` passed with containerd v2.1.6,
  runc v1.3.4 and CNI plugins v1.8.0. It verified cross-node traffic and
  API streams, Helm install, upgrade, rollback and uninstall, and
  containerd restart with the same Pod and container identities. Both
  nodes released all Pod addresses. See `/tmp/litek8s-spec14-cri-8d986f01-2.log`.
- Rust 1.99 Clippy completed for both `84fa782a` and the integrated code.
  The candidate has additional warnings about argument counts, redundant
  borrows and small collection idioms. Logs are
  `/tmp/litek8s-spec14-clippy-main-84fa782a.log` and
  `/tmp/litek8s-spec14-clippy-8d986f01.log`.

## Release gates

Record the final candidate and merge revisions and associate each
verification run with its build, backing store, runtime and network
profile. Use the repository's paired API benchmark and PGO workload
harness for resource validation. Signed macOS qualification is deferred
from the merge to the release environment, where the publisher can use
Developer ID and notarization credentials. Verify Gatekeeper and
`dev up` with the resulting distribution artifact.

[Spec 14 qualification](14-security-hardening.md#order-qualification-and-handoff)
