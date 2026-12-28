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

### Checkpoint

For `03161dfc`, **31 distinct diagnostic IDs passed** in 32 passing
executions. Two IDs failed and remain under investigation. Another
2,711 have no live attempt on this build. **2,713 remain open**.
There are no accepted skips or exclusions. The conformance controls
and stock comparisons are separate. The 462-case release gate has
not been rerun here.

**Next run** is B06 on an idle Fedora host. Run 343 (Cluster) and 344
(Local) individually using the same verified build. Collect per-rollout
HTTP counts, endpoint membership, readiness and CPU pressure. The pinned
test requires at least 95% success for each rollout. If the host remains
busy, continue B08 (665, 738, 739) on separate guests when capacity allows.
Keep B07 open for the authorization and method checks above.
