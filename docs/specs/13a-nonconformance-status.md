# Spec 13a · Kubernetes v1.37.3 diagnostic results

[Current checkpoint](#checkpoint) · [Español](../es/specs/13a-nonconformance-status.md) · [Pinned catalog](../../compat/nonconformance-catalog-v1.37.3.csv)

## 2026-12-28 · Access controls, volume isolation and Service discovery

The starting revision was `300eaf6d`. The first candidate was `2faab104`.
The second candidate, `656292ad`, includes the additional LoadBalancer
checks below. The combined revision `03161dfc` adds DNS and runner changes.
The [historical results](../../compat/NONCONFORMANCE.md)
remain separate. Only verified live attempts count toward the campaign.

### Findings and shipping decisions

| Investigation | Evidence and fix | Impact and regression risk |
| --- | --- | --- |
| B01 · 1068, 1069, 1070 | `kubelet_healthz_reviews_bearer_access_for_the_serving_node` reproduced HTTP 200 for a signed ServiceAccount token limited to `nodes/configz`. The HTTPS handler bypassed review. `70a245b7` checks `get` on `nodes/healthz` or `nodes/proxy` for that node. Both grants give 200. Unrelated or wrong-node grants give 403, absent or invalid credentials 401. | Ship the RBAC fix. Only the health response was exposed. Anonymous port 10250 probes need credentials. API server probes keep their existing policy. |
| B02 · 345 | The bundled listener accepted an excluded sticky client and Local DNAT forwarded without a source check. `1a5988ec` checks the actual peer at connection time and the original source before direct forwarding. Tests cover changes, clearing, affinity, NodePort and ClusterIP. | Ship to prevent access from excluded clients. Clients behind NAT must allow the translated address. Existing connections and separate NodePorts remain independent. |
| B02 · restart control | The legacy sync regression retained unrestricted DNAT when another process owned the port. `445081e9` retires stale rules for known ports even when bind fails, preserving unrelated rules. | Ship with the routing fix. This affects older Service streams after restart. Full snapshots already replace the chains. |
| B02 · rule count | With 64 CIDRs, 10 local endpoints and ClientIP affinity, the first fix emitted 1,280 DNAT rules per port. `59ef6d8b` uses 64 source checks and 20 DNAT rules. Tests check port matching, legacy cleanup and external takeover. | Ship to limit memory and restore costs. Verify the extra NAT chain on Linux with allowed and excluded sources. |
| B02 · admission control | The API accepted `192.0.2.17/0`, which masks to all IPv4 addresses. `656292ad` rejects new ambiguous ranges and preserves existing CIDR strings on unrelated updates. | Ship to reject configuration errors before publication. Manifests with invalid new values need correction. |
| B03–B05 · independent `subPathExpr` control | `hostpath_subpath_expr_requires_all_variables_before_mounting` started a container when the sole variable was empty. This selected the volume root. `2faab104` shares strict variable expansion across volume types. Empty and missing values now block creation, while a valid directory and escaped dollar sign work. | Ship to protect sibling data. A misconfigured Pod can now wait with `CreateContainerConfigError`. Recreate existing containers to apply the check. This finding is independent of the upstream symlink assertions. |
| B10 · 320 | The new API-to-DNS regression returned HTTP 422 for `1gateway`. Kubernetes 1.37 enables [RelaxedServiceNameValidation](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L2054-L2058) for all clusters. `689b01dd` accepts leading digits and resolves the assigned ClusterIP. | Ship for manifest compatibility. Low risk. The single-label and length restrictions still apply, including to generated names. |
| B10 · 315 | The split-slice test returned both A records but no SRV answer for the extra HTTPS port. `03161dfc` takes each port and its ready addresses from the same EndpointSlice. | Ship for discovery on selectorless headless Services. Extra names can now be visible in DNS. Tests preserve protocol checks and the selector-based filter. Forwarding is unchanged. |
| B61 · 1536 | The runner rejected a [Linux default-mode check](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/storage/empty_dir.go#L316-L321) that omits `emptyDir.mode`. `23b85976` enables that selection on bundled Linux. | Ship the runner change. The inventory guard and report checks remain in place. The old verdict stays intact. Explicit modes 1537 and 1538 remain blocked. |

The reference implementation checks [node subresources](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/server/auth.go),
[Service source ranges](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/apis/core/validation/validation.go)
and [subpath variables](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/container/helpers.go).
The stock kubeadm fixture has no cloud load balancer. Case 345 requires
a reachable frontend with distinguishable source addresses.

### Local verification

On macOS arm64 with Rust 1.100.1, the focused worker, proxy and validation
run passed 63 tests. At `03161dfc` the default `dev/cargo test` suite
passed 1,779 tests with five existing ignores. The compatibility suite
passed 42 tests in the working tree and 38 with only committed changes.

The plan assigns all 2,744 IDs once. For all 99 `catalog` selections
(1,421 IDs), the pinned Darwin arm64 binary produced exactly the planned
parallel and serial names in both the selection and the preflight JUnit.
Another 48 IDs in nine groups require a runner, provider or node OS
review. The remaining 1,275 are in H01–H06. The five
`Variable Expansion .*subpath` conformance names were also checked. These offline checks
used seed 137003 and one worker. Private logs are under `target/spec13a/`.

Clippy was unavailable for the installed 1.100.1 toolchain. With 1.99.0,
`dev/cargo clippy --features ui-client --all-targets -- -D warnings`
failed on both `300eaf6d` and `03161dfc` with the same 283 diagnostics by file
and message.

### Fedora amd64 · live runs

All selections use the unmodified Linux amd64 Kubernetes v1.37.3 suite
and matching kubectl, seed 137003 and one Ginkgo worker. Each row below
identifies the private results on Fedora. The driver and `--check-live`
must both exit zero. SHA-256 values for the stock client files follow.

```text
archive   57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33
e2e.test  8cc673218a2768e651d477de460ecb10cf3eed5ac645d64de610f47076075671
kubectl   9a1b55af2795b25dd288dbef62387db9b5530087ab918d28c6ad067f2e3cb07c
Ginkgo    89eef2781490f3b467ad531c8b590ab64a12a909c7ec9d6d46d6c1db577de764
```

#### Stock reference

Fedora 45 KVM ran three Ubuntu 24.04.5 amd64 guests with Kubernetes
`f81a9c5f95912fd97b7c8aa4966301aeae84a253`, containerd 2.3.8 and runc
1.5.3. The image SHA-256 was
`04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94`.
Each guest used two vCPUs, 4096 MiB and a single 32 GiB disk to accommodate
kubeadm. Compare behavior only. The cluster UID matched throughout and
all three nodes were Ready and untainted.

| Step | IDs | Expected and observed | Driver / checker |
| --- | --- | --- | --- |
| B01 | 1068, 1069, 1070 | HTTP 200, 200, 403 | 0 / 0 |
| B03 | 1900, 1894, 1895, 1896 | Valid directory read and three `CreateContainerConfigError` rejections mentioning `subPath` | 0 / 0 |
| B04 | 1921, 1915, 1916, 1917 | Valid directory read and the same three rejections on direct hostPath | 0 / 0 |

The `300eaf6d` harness recorded all 11 passes without retries or skips.
Teardown exited zero. Guests, switch, tunnel and credentials were removed
and ports were free. Private records at
`/var/tmp/lk-stock-13a.aiHlDFSn/evidence/` include `redacted.json`,
`commands.txt` and `SHA256SUMS`.

A second fresh stock cluster used the same components, sizing and
checks. All 11 additional cases passed on their first attempt.

| Step | IDs | Expected and observed | Driver / checker |
| --- | --- | --- | --- |
| B07 | 170, 171, 186, 188 | Both HEAD probes denied and the workload-specific Secret authorization checks passed | 0 / 0 |
| B05 | 2224, 2218, 2228, 2216 | Four bound local PVs. Valid read, outside path denied, read through a read-only mount, unmount after deletion | 0 / 0 |
| B10 | 317, 315, 320 | Partial names, separate HTTP and HTTPS slices without legacy Endpoints, and `1kubernetes` resolved | 0 / 0 |

[Case 2228](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L378-L392)
only reads the file after mounting it read-only. A write rejection needs
a separate probe.

Independent probes to port 10250 returned the same codes for `/metrics`
and `/metrics/resource`. Missing credentials gave 401, the default
ServiceAccount gave 403 and a `get nodes/metrics` grant gave GET 200 and
HEAD 403. The [upstream authorizer](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/server/auth.go#L83-L99)
leaves the verb empty for HEAD. Teardown exited zero and released all
VMs and ports. The second record is at
`/var/tmp/lk-stock-b07-b05.lgYeTcOl/evidence/` with `redacted.json`,
`commands.txt`, `independent-1/statuses.json` and `SHA256SUMS`.

#### Bundled baseline · `300eaf6d`

Two fresh, UID-verified clusters on Fedora 45 KVM used three Ubuntu
24.04.5 amd64 guests apiece. Each had one vCPU, 512 MiB, separate 8 GiB
OS and data disks, kernel 6.8.0-147 and crun 1.14.1. The image and test
clients matched the stock digests above. Rust 1.100.1 built litek8s
0.2.29. The bundled configuration used built-in networking and local-path
with CSI, DRA and device plugins enabled and no drivers. A private wrapper
and registry mirror staged verified cached inputs.

```text
litek8s   0da7b0d416daff51e0206e018bb74e9374361192cf93ef2b1ca7a4ea937222f5
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Attempt | IDs | Expected and observed | Driver / checker |
| --- | --- | --- | --- |
| B01-01 | 1068, 1069, 1070 | Projected tokens for healthz and proxy gave 200 as expected. The configz-only token got 200 instead of 403 on `192.168.77.81:10250/healthz`. | 1 / 1 |
| B02-01 | 345 | The excluded driver still received HTTP 200 after ten minutes on `192.168.77.81:80`. | 1 / 1 |

Unbound accounts and anonymous probes got 200 on all three health
endpoints. The `/pods` control denied those callers. The LB listener saw
allowed source `192.168.77.83`, excluded Pod `10.42.0.3` and excluded
driver `192.168.77.99`. All three received HTTP 200. The backend saw
`10.42.0.1` for all three. Source filtering needs to happen before relay.

No skips, missing cases, interruptions or retries. Guests, disks, tunnels
and listeners were removed. Private evidence in
`/var/tmp/lk137-initial.dEKdpDdD/` includes `REPORT.md`, `REPRODUCE.md`
and `SHA256SUMS`.

#### First bundled candidate · `2faab104`

The first three fixes ran on the same guest image, sizing, client versions
and crun as the baseline. The amd64 musl build used Rust 1.100.1. B01,
B02 and B07 used separate verified clusters. B10 reused the B07 cluster.

```text
litek8s   3c64e651a3432e91fca932a767c909412e2f638635d30870858141be9a386204
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Step | IDs | Expected and observed | Driver / checker |
| --- | --- | --- | --- |
| B01 | 1068, 1069, 1070 | HTTP 200, 200, 403. Separate probes on all nodes also confirmed 403 for unbound and 401 for anonymous callers. | 0 / 0 |
| B02 | 345 | Ingress .81 saw .82 and .83 as distinct Pod sources. Only .82 connected under the restriction. Both .83 and driver .99 were blocked. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Both HEAD requests got 405 instead of 401 or 403. Both Secret assertions passed. | 1 / 1 |
| B10 | 317, 315, 320 | Partial names passed. Both resolvers missed the HTTPS SRV answer for 120 iterations despite a ready slice. Admission rejected `1kubernetes`. | 1 / 1 |

The Local Service check passed 30 probes including preservation of the
original client IP, NodePort and health check access. Independent GETs
on `/metrics/resource` gave 200 for `nodes/metrics`, 403 for an unbound
identity and 401 for anonymous access. On the separate `/metrics` route
the kubelet-compatible listener rejects HEAD before dispatch and does
not serve general kubelet metrics. Neither 405 establishes authorization.
Keep 170 and 171 open. Recheck the full stock verb and permission matrix
when implementing that API. Returning a fixed denial would hide the
missing positive path.

No skipped or missing cases. Guests, tunnels, credentials, LAN hubs and
mirrors were removed. The private record at
`/var/tmp/lk137-candidate.fClYx1ff/redacted/` includes `validation.md`,
`build.txt`, `ingress-redacted.csv` and `local-redacted.csv`.

#### Bundled access recheck · `656292ad`

The verified source tree was `6d73817490432a4508a383cbd94aaa4635bc9798`.
The three fresh guests matched the baseline sizing, Ubuntu image,
crun and default driver-free configuration. All three were Ready and ran
the verified release binaries. The native amd64 musl build used Rust
1.100.1, LLVM 23.1.5 and server PGO.

```text
litek8s   f3c9574fa61ce2e7174711bba2f0f2752260879373972caddec5831819a1c30c
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

Attempt 01 combined **B01** (1068, 1069, 1070) and **B02** (345).
All four assertions passed. Driver and checker exited zero without skips,
missing cases or retries.

- The healthz and proxy grants received 200. Configz and wrong-node grants
  received 403. Anonymous requests and invalid tokens received 401.
- In a separate Local Service check, swapping the allowed CIDR reversed
  access for two external clients. All 16 incoming connections were
  observed. The source jump and DNAT counters agreed. NodePort worked on
  all eight attempts. Clearing and deleting the rules succeeded.
- Creating a Service with `192.0.2.17/0` returned HTTP 422. A subsequent
  GET returned 404.

The cluster, driver and clients were torn down. All six VMs, the tunnel,
LAN hub and mirror stopped and all assigned ports were free. Private
evidence is in `~/.cache/lk-b01b02-final.M9wAGPjb/` on Fedora, under
`result.json`, `attempts/01/` and `evidence.sha256`.

#### Bundled storage · `2faab104` and `656292ad`

Each release above used a separate fresh cluster with a distinct UID and
verified binary and shim digests as listed above. The storage fixtures
used Ubuntu 24.04.5 image SHA-256
`ce8aacfc51dca2628edf87901336f21d0443bb9961d8523e727f33d76c2c77e2`,
the same three-node shape, crun 1.14.1, bundled defaults and Ginkgo 2.32.0.
The optional configz endpoint returned 404. Processes, integration
settings and node annotations verified the configuration.

| Step | IDs or focus | `2faab104` | `656292ad` |
| --- | --- | --- | --- |
| B03 | 1900, 1894, 1895, 1896 | 4/4 | 4/4 |
| B04 | 1921, 1915, 1916, 1917 | 4/4 | 4/4 |
| B05 | 2224, 2218, 2228, 2216 | 4/4 | 4/4 |
| Conformance | `Variable Expansion .*subpath` | 5/5 | Interrupted, then 5/5 |
| Independent Pods | Empty and populated expression | 2/2 | 2/2 |
| B61 | 1536 alone, harness `23b85976` | No run | 1/1 |

In each 12-case run, logs confirmed four successful payload reads and
seven rejections before any main container started. The remaining case
unmounted after deletion. The independent reader with an empty value
stayed in `CreateContainerConfigError`. The populated reader saw only
its selected data. A write through the read-only mount failed. B61
omitted the mode and independently measured 0777. Driver, Ginkgo,
selection and applicable live checks exited zero for the credited runs,
with no skips or missing cases.

The first `656292ad` conformance host command exited 143. The recovered
guest JUnit showed five passes and Ginkgo exited zero, but the driver
exit was unavailable. No credit for this attempt. The retry ran after
a readiness and namespace cleanup check. No test Pods, PVs, mounts
or runtime bundles remained. Guests, tunnels, credentials, hubs and
listeners were removed. Retain setup retries and all attempts in
`/var/tmp/lk13a-b03-05.ubEUirMu/` on Fedora. See `verified-results.json`,
`evidence/validation.json`, `656292ad/evidence/validation.json` and
`656292ad/attempts/expr-01.status`.

#### Combined build · `03161dfc`

Two independent clusters used the same binaries, baseline Ubuntu image,
three-node sizing and verified bundled defaults. Both had three Ready
nodes, crun 1.14.1, negotiated interfaces, no drivers and local-path as
the only default. Source tree `effb3de64281ca4dd9852d69ae285e6b0f399563`
includes all nine changes. The second cluster reused the release without
recompiling.

```text
litek8s   89090d0ff0b641a2a24b1ee540f084a38268e74f57f50e402faf39d9f49990b7
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Cluster and report | Exact selection | Expected and observed | Driver / checker |
| --- | --- | --- | --- |
| 1 · B10 | 317, 315, 320 | Partial names, split HTTP/HTTPS SRV records and numeric Service names resolved. | 0 / 0 |
| 1 · bundled-services | 299, 300, 315, 318, 435, 442, 446, 458, 459, 460 | All ten passed, including the repeat of 315. | 0 / 0 |
| 1 · Conformance | `DNS should resolve DNS of partial qualified names for services` | The headless and ordinary Service lookups passed. | 0 / 0 |
| 1 · B01 | 1068, 1069, 1070 | HTTP 200, 200, 403 | 0 / 0 |
| 1 · B02 | 345 | Access followed the requested CIDRs as they changed. | 0 / 0 |
| 2 · B03–B05 | 1900, 1894, 1895, 1896, 1921, 1915, 1916, 1917, 2224, 2218, 2228, 2216 | Four payload reads, seven outside-path denials, four bound static PVs and successful unmount cleanup. | 0 / 0 |
| 2 · B61 | 1536 | The mounted directory had mode 0777. | 0 / 0 |
| 2 · B07 metrics | 170, 171 | Both HEAD requests returned 405. The assertion accepts 401 or 403. | 1 / 1 |
| 2 · B07 Secrets | 186, 188 | The assigned workload's Secret was accessible. The unrelated Secret was forbidden. | 0 / 0 |

All 28 additional DNS checks passed across UDP and TCP, including
filtering unready addresses, five valid digit-leading names and six
invalid names rejected with HTTP 422. On cluster 2, independent GETs
to `/metrics/resource` returned 401 anonymously, 403 without permission
and 200 with `get nodes/metrics`. The B07 HEAD mismatch reproduced.
No cases were skipped, missing or interrupted on this build. Both
fixtures were removed and their ports released.

- Cluster 1 retained `REPORT.md`, `evidence/verified.json` and
  `attempts/` in `/var/tmp/lk13a-03161dfc.DdcrMNlc/`.
- Cluster 2 retained `REPORT.md`, `meta/results.json` and `SHA256SUMS`
  in `/var/tmp/lk13a-final.Tef47ClJ/`.

**B06 capacity checks.** The first check exited 2 with eight other guests
and active Rust builds. After teardown a second check still found four
QEMU guests, rustc using 99% CPU and a live e2e process. Neither 343 nor
344 ran. See `/var/tmp/lk13a-b06-03161dfc.3M0zhX6l/capacity.txt`.

### First checkpoint

For `03161dfc`, **31 distinct diagnostic IDs passed** in 32 passing
executions. Two IDs failed and remain under investigation. Another
2,711 have no live attempt on this build. **2,713 remain open**.
There are no accepted skips or exclusions. The conformance controls
and stock comparisons are separate. The 462-case release gate has
not been rerun here.

## 2026-12-28 · Node access, resource changes and graceful termination

### Findings and shipping decisions

| Cases | Regression and fix | Impact and regression risk |
| --- | --- | --- |
| B07 · 170, 171 | The signed-token regression received 405 before authentication. `35880536` reviews the actual HTTP method before dispatch. An older agent that omits the method still requests GET. An authorized GET of `/metrics` now reports node identity and active Pod sandboxes. | Ship for kubelet clients that check access before scraping. Moderate risk because the new route must enforce node RBAC. HEAD requires wildcard verbs on the metrics subresource because the upstream authorizer uses an empty verb. |
| B09 · 862, 863, 457 | Both graceful deletion regressions failed when teardown stopped all probes. `28e6aee4` keeps readiness checks on started containers until each stops. Startup and liveness checks end as grace begins. | Ship to prevent new traffic to backends that stop serving while draining. Moderate risk around shutdown ordering. A full status queue can delay an update, but forced deletion still proceeds. |
| B08 · independent QoS control | While diagnosing 665, the status test got Burstable for a Pod with only a device request. `67cc0465` uses nonzero CPU and memory at the effective scope for status and resize admission. Tests cover storage, zeros, init containers, equivalent quantities and Pod budgets. | Ship to keep status and resource policy consistent. Low to moderate risk for old Pods with absent or zero requests. |
| B08 · 665, 669, 679, 763, 793 | The OCI bundle lacked `process.oomScoreAdj` and the worker passed no score. `5b9a5099` uses the granted memory request, QoS and node capacity at launch. A 512 MiB unit test checks 932 → 942 → 932 for 35 → 30 → 35 MiB across distinct attempts. | Ship for correct victim selection under memory pressure. Moderate risk because kernel priorities change. Running processes retain their score. Negative values require the runtime to have `CAP_SYS_RESOURCE` in the initial user namespace. |
| B09 · 440 | The worker timed out waiting for eviction. `e9c2902f` checks a limited crun container's writable files and managed logs even without node pressure. The test keeps the Pod at 5 MiB, ignores stale attempts and evicts at 10 MiB. | Ship to reduce disk exhaustion. Moderate risk from I/O and termination of previously unlimited workloads with declared limits. Only regular containers and restartable init containers in noncritical Pods are checked. The ten-second sample stops at 10,000 entries or 64 levels per writable layer. Large trees and deleted open files can be undercounted. Shared volume limits are separate. |
| B09 · 844 | The node Pod proxy returned 404. A port-qualified grant gave 403 and the direct inventory lacked phase. `9427be1d` negotiates a read of actual worker views, including the Running phase during preStop. Both discovery formats advertise GET only. | Ship for drain diagnostics. Moderate risk from a cross-namespace inventory. Require `get nodes/proxy` with the literal requested name, including a port when present. Accept only the Pod list and the kubelet port. The agent receives no URL or token. The proxy limits replies to 4,096 entries, 1 MiB and five seconds. Older or offline agents give 503. |
| B09 · 862, 863, 457 | The first readiness report during grace made the API delete a Pod whose process was still alive. `1a809a70` keeps ordinary updates until the assigned node confirms shutdown for the same UID or a force delete wins. The last finalizer and node confirmation can arrive in either order. | Ship to prevent premature name reuse and loss of serving state. Moderate risk if node confirmation is lost. The Pod can remain terminating until reconciliation or force deletion. |
| B11 · 410, 412 | Host ClusterIP traffic reached only the local backend. The regression found no source translation for remote delivery. `39f851cb` uses the bridge gateway when a local address outside the Pod CIDR reaches a remote Pod over WireGuard after Service DNAT. | Ship to restore host and hostNetwork access. Moderate risk because remote backends see the bridge gateway. The rule requires bundled crun, the built-in proxy and the overlay. It excludes Pod clients, local endpoints and direct NodePort connections. |

The [upstream OOM policy](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/qos/policy.go),
[probe tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/container_probe.go),
[preStop test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pre_stop.go)
and [eviction manager](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/eviction/eviction_manager.go)
define the comparisons. The storage check covers container limits on
the bundled filesystem. This work does not add Pod-level resource resize,
DRA memory accounting or a general-purpose node proxy.

### Local verification

On macOS arm64 with Rust 1.100.1, the focused runs passed 8 authorization
checks, 7 defaults and resize tests, 23 OOM and resize tests, 11 storage,
pressure and termination tests and 24 node inventory and related checks.
Some controls recur across runs. The default `dev/cargo test` suite
passed 1,787 tests at `5b9a5099` and 1,794 at `9427be1d`, each with five
existing ignores. The Python compatibility suite passed 38 tests from
the committed archive and 42 in the working tree.

The pinned Darwin binary matched all 63 selections across ten groups,
including repeats, in both the offline lists and the preflight JUnit.
These covered B01, B06–B09, B11, the extended B08 sample, the B09 probe
subset, `bundled-drain` and `bundled-resize`. Clippy with Rust 1.99.0
and warnings denied still failed with the same 283 diagnostics by file
and message as `03161dfc`. Private logs are in `target/spec13a/round2/`.

The two API regressions lost the Pod and retained a 30-second grace
after shutdown respectively. Both passed with the fix, along with 81
other targeted checks. In the first full run on `1a809a70`, 1,684 library
tests passed and one scheduler test failed. Its fixture assumed that a
user releasing a finalizer meant the victim had exited. Test-only
`8bf4b51e` now checks that nomination still protects the replacement
through another scheduling cycle, then sends the missing acknowledgement.
All 1,796 active tests passed on rerun with five existing ignores.

The host ClusterIP regression and 70 related network, proxy and policy
checks passed. On `39f851cb`, all 1,797 active tests passed with five
existing ignores. The Clippy comparison was unchanged.

A second preflight matched 27 selections across 12 groups, including
individual B06 rollout tests, split B09 and B11 groups, combined B01
and B07, B08 and the next B12 and B13 cases. Offline matches receive
no live credit.

### Fedora amd64 · Kubernetes v1.37.3

All runs below used the pinned clients above, seed 137003 and one Ginkgo
worker. Rows give driver and exact-selection checker exit codes. A failed
batch keeps its original exit codes even when individual assertions passed.

#### Stock B08 and B09

A fresh stock cluster matched the preceding kubeadm profile, source,
image and client digests. Each of its three guests had two vCPUs, 4096 MiB
and a 32 GiB disk. All 14 cases passed on the first attempt. Compare
behavior only, since the fixture sizes differ.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B08a | 738, 739 | BestEffort resource changes were rejected. | 0 / 0 |
| B08b | 665, 669, 679, 763, 793 | PID 1 scores for 665 and 763 were 992 → 993 → 992. For 669 they were 992 → 990 → 992. Case 679 stayed at 992 without restarting. Case 793 kept −997 through both restarts. | 0 / 0 |
| B09a | 862, 863, 844 | The first two lost readiness after 5.875 and 5.049 seconds while Running, with zero restarts. Case 863 exited 137 after grace. The preStop Pod stayed Running. | 0 / 0 |
| B09b | 440, 448, 449, 457 | The eviction led to connection refusal. Healthy terminating endpoints served in both Local cases. The unready endpoint stopped serving. | 0 / 0 |

The optional EndpointSlice observer replayed watch history after a null
array. An idle setup supervisor exited 143. Both observations were
independent of the successful test processes. All three nodes remained
Ready with the expected identities. Teardown exited zero and removed
the guests and credentials, releasing the ports. Fedora retained
`findings.md`, `redacted.json`, `commands.txt` and `SHA256SUMS` under
`/var/tmp/lk-stock-b08-b09.kEqUxzOO/evidence/`. The manifest SHA-256 is
`99d9e3fb234a152f5a32beb4db55cf3811dc6807af7e8c37108c37f147be8ab2`.

#### Additional bundled baseline · `03161dfc`

A fresh three-node fixture reused the verified server and shim hashes above.
B06 returned 2 at the capacity check. Two outside VMs consumed about four
cores, so neither 343 nor 344 started.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B08 | 738, 739 | Both invalid changes were rejected. The Pod stayed BestEffort without an allocation. | 0 / 0 |
| B08 | 665 | The API and cgroup agreed after restart. PID 1 reported 0 instead of 935. | 1 / 1 |
| B09 nodes, first attempt | 862, 863, 844 | The host command received SIGTERM. The surviving guest recorded three failed assertions. The LAN hub and mirror stopped and two workers went NotReady. Excluded from totals. | Interrupted |
| B09 nodes, retry | 862, 863, 844 | After recovery with the original node UIDs, readiness stayed true after the probe files disappeared. The node Pod lookup returned 404. | 1 / 1 |
| B09 Services | 440, 448, 449, 457 | The Pod stayed Running with 10 MiB against 5 MiB. A Pod reached the peer Local NodePort. Case 449 passed. The backend in 457 returned 503 on `/readyz` but the API still reported Ready and the Service returned 200 on `/hostname`. | 1 / 1 |

Three individual assertions passed and seven failed across ten distinct
IDs. The recovered attempt remains separate. Host pressure rose during
the Service group. All fixtures were removed and 4,866 checksums verified
in `/var/tmp/lk13a-resume.Rmj8OdbS/` (`REPORT.md`, `PREPARATION.md`,
`SHA256SUMS`).

#### Bundled · `5b9a5099`

The first new Rust 1.100.1 musl release matched tree
`9bca9917bb7a4a801c26ecb6174feb01c7f72505`. All three small Ubuntu
guests used the verified image, crun 1.14.1 and bundled defaults above.
Server and shim SHA-256 values follow.

```text
litek8s   eaa46437642aa67d3a0741d9b3857b5d735625e2dece1355a448a309df9f870f
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B08 | 665 | The score changed from 924 to 935 and back to 924 on rollback. The three attempts matched the resource reports and cgroups. | 0 / 0 |
| B08 | 738, 739, 669, 679, 763, 793 | All six passed. In 679 the cgroup changed but PID 1 kept the score 924. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Both metrics probes and both Secret checks passed. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Both grants and the denial passed. | 0 / 0 |
| B09 | 862, 863, 457 | All three Pods disappeared from the API while Ready, with the original PID 1 alive. In 457 the same process was still alive four minutes later. | 1 / 1 |

The 14 individual passes and three failures involved no skips, missing
cases or retries. Independent PID 1 measurements for Guaranteed,
BestEffort and Burstable with 8 MiB requested were −997, 1000 and 983.
Both HTTPS metrics routes passed all 32 authorization checks, including
different nodes. The running-Pod gauge went 0 → 1 → 0.

Teardown exited zero and removed guests, disks, sockets, credentials and
tunnels. In `/var/tmp/lk13a-5b9a5099.ZXbaz0df/` see `REPORT.md`,
`evidence/results.json` and `attempts/B09-01/grace-evidence.json`.
The 866-file manifest SHA-256 is
`f570d3c671f3c21b944d21c1dbaeea446ea4537eb3871b3045de93688b5504c9`.

#### Stock B11

The same kubeadm profile on three fresh guests passed 413, 415, 410, 412
and 417 on the first attempt (driver and checker 0 / 0). All nine HTTP
and UDP paths from Pod and hostNetwork clients to ClusterIP and NodePort
reached all three named backends. Backend logs matched 37 replies. Two
additional Pod ClusterIP dials had no matching reply. The NodePort target
was a different node from the clients. Teardown removed all three guests,
credentials, switch and tunnel and released the ports.

See `findings.md`, `redacted.json`, `B11-1-observation/backend-evidence.json`
and `SHA256SUMS` under `/var/tmp/lk-stock-b11.57rTkPKn/evidence/`.
JUnit SHA-256 was
`1c688831f550c2679156f368c2e8ce85e2c12dbb2a2ea4bf0e57518acbe84a37`.
Manifest SHA-256 was
`11c678f78042de0a9483e2f8d40e58e0c33b505d2faf4a89dd6d1b3efbbaf522`.

#### Bundled · `9427be1d`

The release matched tree `904891a1378e9930cf642a81417a327edd204929`.
The following digests identify the binaries on the small guests.

```text
litek8s   c6d8061148ddfd4a2748e49410afa12a5fc30865f03581a1bb1b3ee955f4a1ca
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| Recurring resize | 719–731, 734–747 | All 27 assertions passed. | 0 / 0 |
| B08 controls | 669, 679, 763, 793 | All 12 PID 1 samples matched. | 0 / 0 |
| B11 | 413, 415, 410, 412, 417 | Only 413 passed. Host HTTP and UDP reached just the local ClusterIP backend. Pod UDP reached all three by ClusterIP, then failed at NodePort. Independent UDP NodePort access failed too. | 1 / 1 |

This fixture passed 32 of 36 individual cases. B06 could not start with
seven other guests and three Rust compilers. See `REPORT.md`,
`evidence/replay-final/runs.json`, `attempts/B11-01/verified-routes.log`
and `SHA256SUMS` in `/var/tmp/lk13a-test9427.HmQTtxrZ/`.

A separate fixture directed requests to a single remote Pod. Host
ClusterIP TCP and UDP each failed three times with the default source and
succeeded three times when bound to the local Pod gateway. The receiving
WireGuard interface recorded 18 frame errors for 18 missing packets
sourced outside the sender's Pod CIDR. TCP NodePort passed 9/9, UDP
NodePort failed 9/9 and two extra UDP probes received ICMP port unreachable.
All 68 probes are recorded in `evidence/trials.csv` alongside `REPORT.md`
and `SHA256SUMS` under `/var/tmp/lk13a-net9427.VlpjVqjp/`. Both fixtures
released all three guests and all 11 ports each.

On another cluster with the same release, 14 of 18 distinct IDs passed
individually. The planned repeat of 449 also passed. All nine drivers
finished with the expected selections, no skips or retries, and the
results were replayed from the retained reports.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B09 eviction | 440 | The agent counted 10 MiB of data and 4 KiB of logs. It evicted the Pod in 13.9 seconds. An independent connection was refused. | 0 / 0 |
| B09 preStop | 844 | The agent reported Running 22.7 seconds into the 30-second grace period. | 0 / 0 |
| B09 probes | 862, 863 | Both disappeared from the API after about 1.1 seconds. The same UIDs remained Running on the node for at least another 22.7 and 28.8 seconds. | 1 / 1 |
| B09 Services | 448, 449, 457 | In 448 a Pod reached the peer NodePort. Case 449 passed. In 457 the Pod disappeared after 6.1 seconds and remained Running on the node for another 293 seconds. | 1 / 1 |
| Recurring drain | 449, 451 | Both internal traffic policies used the serving fallback. | 0 / 0 |
| B08 | 665, 738, 739 | PID 1 scores were 924 → 935 → 924. The two invalid changes caused no restart. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Both probes and both Secret checks passed. | 0 / 0 |
| B01 | 1068, 1069, 1070 | The two grants and the denial passed. | 0 / 0 |
| Conformance control | PreStop should call prestop when killing a pod | Passed independently. | 0 / n/a |

Three controls clarify these results.

- The Service selector in 440 never matched the Pod. Its EndpointSlice
  was empty throughout. A separate matched pair failed first because the
  host used its default source address. Repeating with the Pod bridge
  gateway reached both writers before eviction. Under the same 5 MiB
  limit, the 2 MiB writer still served after 24 seconds. The 10 MiB
  writer was evicted and its Service refused connections.
- Real tokens with exact bare or port-qualified `nodes/proxy` grants
  returned 200 for the corresponding inventory. Mismatched names, a
  different node and a `nodes/pods` grant returned 403. Ports 80 and
  10255 returned 404 for an administrator.
- After the upstream cases the LAN hub exited during setup of a
  finalizer comparison. It restarted with the same guests and UIDs.
  The first comparison and the repeat with all nodes Ready agreed.
  At 1.86 seconds the plain Pod returned 404 and its peer with a
  finalizer returned 200 with Ready false. Both were Running on the node.

All three guests and nine drivers were removed and 11 ports released.
Fedora retained `REPORT.md`, `evidence/replay-final/results.json`,
`attempts/B09-service-01/448-evidence.json`, `attempts/direct-02/`,
`attempts/grace-control-02/` and `SHA256SUMS` in
`/var/tmp/lk13a-combined.vCBnzDxO/`.

#### Bundled · `1a809a70`

The shutdown acknowledgement fix ran on a fresh small cluster with
tree `044ba9aefdd29cfeff197ecffb685bf7e6d5a821` and matching release
digests on all nodes. Of 18 diagnostic IDs, 17 passed. The separate
conformance control passed. No driver was interrupted or retried.

```text
litek8s   1c66dd2d7205a570a9f66bb970e9d9873260b327ae31dac04273c72d4e25f4ae
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B09 probes | 862, 863 | Both Pods became unready while Running with PID 1 alive and no restarts. API deletion followed about 26 and 19 seconds later. | 0 / 0 |
| B09 unready | 457 | The terminating endpoint changed from serving to non-serving with PID 1 still alive. New Service requests stopped reaching it. | 0 / 0 |
| B09 Local NodePort | 448 | The Pod reached a peer address and received HTTP 200. The assertion expected a connection error. | 1 / 1 |
| B09 preStop | 844 | The Pod remained Running during preStop. Deletion took 30 seconds. | 0 / 0 |
| B09 eviction | 440 | The over-limit Pod was evicted. The connection was refused. Both matched-selector controls passed again. | 0 / 0 |
| Recurring drain | 449, 451 | With Local policy only the local Pod received five replies. With Cluster policy both Pods got five replies each. | 0 / 0 |
| B08 | 665, 738, 739 | In 665 three distinct container IDs accompanied the change and rollback. Both invalid changes were rejected. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Both grants and the denial passed. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Both probes and both Secret checks passed. | 0 / 0 |
| Conformance control | PreStop should call prestop when killing a pod | Passed independently. | 0 / n/a |

B06 had only an offline preflight. The last sample found four other VMs
and active builds. All owned VMs, disks, credentials, sockets and ports
were released. No guest OOM kills or service restarts were observed.
See `REPORT.md`, `B09-priority.md`, `evidence/outcomes.csv` and
`CONTENTS.sha256` in `/var/tmp/lk13a-verify.GnpCH3o7/`. Manifest SHA-256
was `dbc9ceea320ee10dc63ae179ed4e84928004d9942fade86ad15b4ed3a13c4d98`.

#### Bundled · `39f851cb`

A fresh small cluster ran the combined release from tree
`45f486890b94c4488abd111c8cf89175ed3bcec9`. All 3,931 files and modes
matched after reconstruction.

```text
litek8s   06b6b7cde717a465c30f1b3df6045cfd98d2b4ae15c0841c0f3056adb12cdec4
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B11 host HTTP | 410 | The host reached all three backends. The source node counted two SNAT packets for the two remote backends. Counters on the other nodes stayed flat. | 0 / 0 |
| B11 Pod HTTP | 413 | All three backends responded with no change in the host SNAT counters. | 0 / 0 |
| B11 UDP | 412, 415, 417 | Host and Pod ClusterIP requests reached all three backends. The first failing step in all three cases was UDP NodePort. Each received zero replies in 39 attempts. | 1 / 1 |
| B09 probes and unready endpoint | 862, 863, 457 | Both probe Pods became unready about 5.1 seconds after deletion started, while Running with zero restarts. The unready endpoint stopped serving. | 0 / 0 |
| B09 controls | 844, 440, 449, 451 | The preStop Pod remained present for 30.1 seconds. Eviction and both terminating endpoint policies passed. | 0 / 0 |
| B01 | 1068, 1069, 1070 | All three health access checks passed. | 0 / 0 |
| B07 | 170, 171, 186, 188 | All four identity and Secret checks passed. | 0 / 0 |
| B08 | 665, 738, 739 | Three PID 1 instances scored 924 → 935 → 924. The cgroup limits matched Pod status through restart and rollback. Both invalid changes were rejected. | 0 / 0 |
| B09 Local NodePort | 448 | A Pod on lk1 requested lk3's port and received the name of the sole terminating, serving backend on lk1. The assertion failed because the connection succeeded. | 1 / 1 |

All 42 independent HTTP and UDP controls passed, including source
addresses and SNAT counters across the three nodes. The host's UDP
ClusterIP traffic reached each backend, with four SNAT hits for four
remote packets. Pod requests left the counters unchanged. There was
neither a UDP listener nor a DNAT rule for UDP NodePort 30001.

The post-suite B06 capacity gate exited 2. Four other guests used about
two CPUs and the host reported CPU pressure. Neither 343 nor 344 ran.
All nine driver reports were checked again, including the failed
groups. All 126 archived files matched. Teardown exited zero and
released the guests, credentials and 11 ports. The last 448 backend
was still terminating when the fixture was removed. Its eventual exit
time was not observed.

Private evidence is under `/var/tmp/lk13a-39f851cb.iIDqDxLh/`. See
`REPORT.md`, `evidence/results.json`, `evidence/448-check.log`,
`evidence/B06/capacity-343/gate.json` and `CONTENTS.sha256`.
The manifest SHA-256 was
`3b5d6031950652656f532b8b18ad4de5c72ccc43ccfac7dbc65ec046392e1345`.

### Unresolved Service behavior

**B09 · 448.** The [upstream case](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L3156-L3238)
expects a Pod's request to another node's Local TCP NodePort to fail
when only the source node has a serving, terminating endpoint. On
`9427be1d` the Pod received HTTP 200 and the expected backend name.
The endpoint was terminating, serving and unready. The source bridge's
TPROXY counter for the peer address and port rose by six packets.
The response alone does not show that the destination node forwarded
external traffic.

The [bundled proxy](../networking.md#loadbalancer-services-on-servers-and-nodes)
deliberately keeps cluster-wide choices for Pod clients. The
[S11 acceptance case](../../compat/cases/S11-loadbalancer.sh) requires
peer access and egress policy enforcement with a ready backend. Keep
448 open. On `1a809a70` an independent Pod reached the peer NodePort
with a ready backend and with a serving, terminating backend. An external
guest got a reset on the peer and HTTP 200 on the backend node. With
serving false, neither NodePort returned HTTP, although the backend
Pod IP still answered. Repeat the Pod and external client matrix with S11
before any policy change. Investigate immediately if an external client
can use a node without a local endpoint or a non-serving endpoint is
selected.

**B11 · 412, 415, 417.** The bundled proxy handles UDP for ClusterIP.
[Listener selection](../../src/kube/service.rs) publishes TCP NodePorts
only. The UDP tests and packet captures show a real limitation for clients
using allocated UDP ports. Keep these IDs open. A general implementation
must handle port conflicts, source preservation, Local and Cluster
policies, affinity, NetworkPolicy and stale flow removal during endpoint
and Service changes. Verify those controls and rerun all five B11 IDs
before claiming UDP NodePort support.

### Checkpoint

On `39f851cb`, **19 of 23 distinct IDs passed**. Four failed (412, 415,
417 and 448) and remain under investigation. The other 2,721 have no
live attempt on this build. **2,725 remain open**. There were no skips,
missing cases, retries or accepted exclusions. Earlier builds, stock
comparisons and independent controls do not add to this count. The
462-case conformance gate has not been rerun.

**Next run** is B06 on an idle Fedora host with the verified release.
Run 343 (Cluster) and 344 (Local) separately. Record HTTP successes
per rollout against the 95% threshold, readiness, EndpointSlice
membership, CPU pressure and API latency. Recheck the recurring resize
suite and previous B01–B11 coverage on the eventual release candidate.

For B12 run 112 alone at least three times on each available platform.
Capture eviction responses, CPU pressure, API latency and the budget at
each request. Compare the ReplicaSet target with matching, ready and
terminating Pods. The [budget controller](../../src/kube/controllers/misc.rs)
currently derives the percentage from matching active Pods. Check whether
that difference affects the decision before attributing a failure to
load. Continue with B13–B16 and the extended controls in the plan.
