# Spec 13a · Kubernetes v1.37.3 diagnostic results

[Current checkpoint](#checkpoint) · [Español](../es/specs/13a-nonconformance-status.md) · [Pinned catalog](../../compat/nonconformance-catalog-v1.37.3.csv)

## Regression candidates and scope

Use the [review tool](../../compat/nonconformance_review.py) to join the
pinned catalog with [case history](../../compat/nonconformance-history-v1.37.3.csv)
and [scope decisions](../../compat/nonconformance-scope-v1.37.3.csv).

```sh
python3 compat/nonconformance_review.py
python3 compat/nonconformance_review.py --ids 9,175,467,1180,1357 --csv
python3 compat/nonconformance_review.py --state open --csv
python3 compat/nonconformance_review.py --state candidate --csv
```

To skip prior passes, filter the complete run plan from the repository
root. Use the resulting `ids` for each step. `--state candidate` selects
regression candidates instead. The tool checks that every inventory ID
appears exactly once before emitting any groups. It retains the original
fixture, setup gate and group instructions. Check prerequisites for the
selected IDs before running them. This command only writes CSV to stdout.

```sh
plan=docs/specs/13a-nonconformance-plan-v1.37.3.csv
python3 compat/nonconformance_review.py --plan "$plan" --state open --csv
```

At `bfe2f703`, 861 cases had credited historical passes and 106 more
had passed during this campaign. The review began with the remaining
1,777 IDs. A candidate needs a litek8s pass. Keep its fixture and
recheck the original assertion on the release build. An open case still
needs investigation. Record a new pass in `pass_revision` only after
verifying selection, assertion and cleanup. Keep all attempts below.

The case CSV preserves the original result in `catalog_x86_64`, its
build in `catalog_revision` and any caveats in `catalog_note`. Compare
these with `assessed` and `pass_revision`. For example, case 500 timed
out in the catalog and later passed on `cedd528a`.

Scope decisions name the specific prerequisite, source lines in
kubernetes/kubernetes v1.37.3 and a condition for reopening. They cover
unconditional skips (`disabled`), retired APIs (`removed`), combinations
the pinned suite excludes (`pattern`), unavailable platforms or providers
(`fixture`), deprecated paths without a supported implementation
(`legacy`), missing components (`component`) and optional features disabled
by default upstream with no equivalent local implementation (`opt_in`).
The feature label alone never excludes a case. These decisions do not
alter runner filters or historical verdicts. For example, the two node
SCTP cases still skip at the [upstream helper limitation](https://github.com/kubernetes/kubernetes/issues/96482).
The storage restart cases need a separate check because local SSH can
reach a worker and the agent can stop independently.

Use `capability` for operations outside a documented storage profile.
Keep the observed failure, the unsupported operation and its reopening
criteria together. Check [local volumes](../local-volumes.md) separately
from [CSI expansion](../kubernetes-integrations.md#csi-filesystem-expansion).

The [159 archived Kubernetes CI reports](../../compat/nonconformance-reports-v1.37.3.csv)
span 13 job names from November 26 through December 28, 2026 UTC.
The builds vary. The `ci_` columns count exact JUnit matches with the
catalog suffix. A missing entry carries no outcome. A skip without a
reason is `unspecified`. Neither missing evidence nor age establishes
an exclusion. To verify the hashes and reproduce the counts, store the
linked XML files under `<archive>/<job>/<build>/junit_01.xml` using the
full job name and pass `--verify-archive <archive>` to the review tool.
Each report must contain one Ginkgo suite with a single `DryRun=false`
property. Ginkgo also marks selected tests as passed during a dry run.

### Reconsider previous exclusions

The [review queue](../../compat/nonconformance-revisit-v1.37.3.csv)
reopens 1,218 of the original 1,396 IDs plus case 327. The other 178
require a second check of their exclusions. The original `queue` and
`prior_scope` stay fixed. Use `review_state` for current progress.

```sh
python3 compat/nonconformance_review.py --revisit --csv
python3 compat/nonconformance_review.py --revisit confirm --csv
python3 compat/nonconformance_review.py --revisit confirmed --csv
python3 compat/nonconformance_review.py --revisit all --state candidate --csv
```

The commands select active cases, pending confirmations, confirmed
exclusions and later passes, respectively. An empty selection exits
nonzero. These filters leave the live test selection unchanged.

After the 31 P0 failures, prioritize UDP NodePort, native NFS, local
volumes and Pod resizing. The 340 capability cases include 11 in the
first group. Qualify isolated local fixtures for Windows, SELinux, CSI,
restarts, 327, OpenStack and CoreDNS. Then investigate the remaining
providers and opt-in features. Keep equivalent controls separate. Require
exact selection, live upstream assertions on litek8s and verified cleanup
before crediting a pass.

| P0 IDs | First decision or prerequisite |
| --- | --- |
| 303, 308 | Try [external forwarding](../kubernetes-integrations.md#external-service-forwarding). Observe continuous UDP NodePort traffic through a target port change and backend replacement. |
| 448 | Check the external proxy's TCP Local policy with a terminating endpoint. Preserve bundled S11 peer access. |
| 1123, 1124, 1212, 1213 | The embedded mock records calls without a mount. Preserve the mount check. Require real publication, GID evidence and both stage retry sequences. |
| 1011 | Preserve ownership during device cleanup across forced deletion, same-name replacement and restart. |
| 2609–2615 | Use assigned disposable blank disks. Check remount, data and group ownership. Reject busy or ambiguous devices and keep raw block mode separate. |
| 1176, 1178, 1180, 1181 | Keep unique attachment names for late status writes. Compare lifecycle by UID separately from upstream name lookups. |
| 429, 549, 559 | Distinguish kubelet chain recovery, a node credential plugin and kubelet mount namespace inspection from the integrated agent's controls. |
| 911, 932 | Require real user namespaces and distinct host mappings before attempting the restricted Pod case. |
| 172, 179, 189 | Establish support for optional projected file ownership across certificates, tokens and trust bundles. |
| 924–926, 1136 | Verify enforcing SELinux and observed labels on the worker, then separate emptyDir relabeling from CSI mount options. |

The 159 archived Kubernetes reports include 44 passes apiece for 303,
308 and 448. The v1.33.13 suite already covers backend replacement and
Local fallback. The target port case is present in v1.37.3. These
observations give no litek8s pass credit.

### Sample device files

Case 941 checks device-plugin allocation with DRA available. Case
1028 requires a plugin allocation and a separate DRA claim in the
same Pod. Run each in its own disposable cluster. The upstream
[sample plugin](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/images/sample-device-plugin/sampledeviceplugin.go#L56-L76)
creates its device files under `/tmp` and returns those paths as node
bind sources. Its [DaemonSet](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/sample-device-plugin/sample-device-plugin.yaml)
does not share that directory. Use the [fixture policy](../../compat/fixtures/spec13a-sample-device-files.yaml)
only for these diagnostics on fresh disposable guests. It gives
the privileged sample plugin write access to the guest's temporary
directory, as in the [device plugin check](../../bench/device-plugin-e2e.sh).
Never install it on shared nodes.

Verify the fixture context, an empty baseline for both named policy
objects, no sensitive files in the guest temporary directory and no
existing files or symlinks at `/tmp/Dev-1` or `/tmp/Dev-2`. Create the
policy and binding before the test. Leave Allocate to create the file.
Verify that the plugin, node and Running consumer see the same device
and inode. Verify DRA inventory and absence of a generated claim
for the plugin request. For 1028 use containerd and also verify the
explicit claim reservation, preparation, CDI edits and unprepare.
Delete the binding then the policy by exact name, check plugin
withdrawal and allocation cleanup, then destroy the guests.

### Embedded CSI mock with a disposable filesystem

Cases 1123, 1124, 1212 and 1213 use the [embedded mock](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L193-L209).
Its [publish method](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
records a directory. The deployed mock overlay cannot propagate a mount
that the embedded driver never made. Keep the litek8s mount check.

Use the [hook fixture](../../compat/fixtures/spec13a-csi-hook-mount.yaml)
only on fresh, isolated Linux guests. Build the [node helper](../../bench/csi-expansion-proxy/cmd/mock-mount/serve_linux.go)
in `bench/csi-expansion-proxy` with
`CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -mod=readonly ./cmd/mock-mount`.
Check the selected cluster, an empty policy and plugin baseline and the
absence of any real volumes. Create the policy and binding before the
test. Check that only the embedded mock's socket changed to
`/csi/upstream.sock`. On the selected guest, start one root helper per
new socket with the unique driver name from its parent directory under
`/var/lib/kubelet/plugins`. The original clients use `csi.sock`.

The helper supports one staged, writable filesystem per driver. It
forwards the original requests, including injected failures. After a
successful publish it bind mounts a private guest directory and applies
any delegated group. It detaches that mount before the mock removes the
target. Check the device, inode and group in the consumer and guest,
both group fields in the original RPCs or all three stage failures and
the successful retry. Require Running, unpublish, unstage and no residual
mounts or journal entries. Stop the helper after cleanup, remove the
binding before the policy and destroy the guests. Never reuse backing
data, claim persistence or count helper tests as upstream passes.

### Deployed mock CSI mounts

Use the [mount overlay](../../compat/fixtures/spec13a-csi-mock-mounts.yaml)
only for extended diagnostics on disposable, isolated guests. Verify the
fixture context and an empty baseline for both named policy objects.
Install the file with `kubectl create -f` before the upstream test and
delete the binding then the policy by exact name during teardown.
The policy checks the privileged mock image and paths before enabling
bidirectional propagation. Confirm both mounts on the StatefulSet and
Pod. This lets the plugin make mounts visible on the node. Never install
this on a shared cluster. The embedded proxy makes no mount to propagate.

Record the driver name, node, socket owner, device and inode while the
driver is registered. Require a real consumer and match its volume to the
driver and host by mount root, device and inode. After upstream cleanup,
record residue before any fixture cleanup. Only a dead `csi.sock` at the
original path under `/var/lib/kubelet/plugins/<driver>/` may be removed.
Require a canonical path without symlinks, the same socket identity, no
remaining Pod, process, registration, mount or journal entry, and no
listener or open descriptor across guest namespaces. Recheck immediately
before unlinking that single socket. On uncertainty, leave it and fail
the run. Repeat all guest checks and require the API to drain.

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

### Second checkpoint

On `39f851cb`, **19 of 23 distinct IDs passed**. Four failed (412, 415,
417 and 448) and remain under investigation. The other 2,721 have no
live attempt on this build. **2,725 remain open**. There were no skips,
missing cases, retries or accepted exclusions. Earlier builds, stock
comparisons and independent controls do not add to this count. The
462-case conformance gate has not been rerun.

## 2026-12-28 · Eviction, host ports and StatefulSet ownership

### Findings and shipping decisions

[Cases 109 and 112](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/disruption.go#L249-L330)
request ten replicas with an exclusive host port on a smaller cluster.
Both check for a `DisruptionBudget` cause on a single eviction request.
That assertion can pass even if the cluster is replacing failed Pods
or using the wrong denominator. A separate quota control isolates the
denominator. The evidence does not establish why every historical
attempt at 112 failed.

| Investigation | Evidence and fix | Impact and regression risk |
| --- | --- | --- |
| B12 · 112, pending budget | A request before the first status update returned HTTP 429 with no cause. `838408e5` supplies the budget name, cause and [ten-second retry hint](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/pod/storage/eviction.go#L413-L432) for a missing or stale observed generation. | Ship so drain clients can distinguish budget denials from throttling. Low risk. Clients may wait longer before retrying. |
| B12 · concurrent eviction control | Reconciliation between a reservation and deletion made a single spare slot available twice. `ad7a70ce` excludes reserved Pods from the healthy count and schedules a check at the first expiration. | Ship to prevent excess disruptions. Moderate risk. A failed deletion can hold capacity for two minutes. Disappearance, deletion or a selector change releases the reservation. |
| B12 · relative budgets | Two healthy replicas out of four requested incorrectly permitted an eviction at a 50% minimum. A Deployment surge also inflated the target. `134b05c0` uses each verified [controller scale](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/disruption/disruption.go#L815-L972) once for percentage minima and either form of maximum unavailability. Scale and ownership changes trigger reconciliation. | Ship to protect availability during drains. Moderate risk. A shortfall or stale owner can block eviction and a healthy surge may permit more. Covers ReplicationController, ReplicaSet, Deployment and StatefulSet. Standalone Pods and other controller types retain active Pod counting. Integer minima are unchanged. |
| B12 · 109, 112 and 1097 | The scheduler assigned conflicting Pods. Node admission rejected them and the ReplicaSet created replacements. `50e1cbd7` checks [explicit host ports](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/scheduler/util/utils.go#L240-L273) for application and restartable init containers. Draining Pods and nominations reserve ports. Preemption spares unrelated Pods. | Ship to avoid resource exhaustion. Moderate risk. A conflicting workload waits for a free port. Different protocols and distinct specific IPs can still share a port number. Direct assignment retains [node admission](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/statefulset.go#L875-L927). |
| B13 · 145, orphaning | Removing the controller reference queued no work on an idle set. `450f2714` looks up the parent of a canonical ordinal in the same namespace. | Ship for timely [readoption](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/statefulset.go#L190-L269). Low risk. The existing checks on selector, ownership and claims still apply. |
| B13 · 145, release | Removing labels also removed the revision hash. Reconciliation deleted a healthy Pod during rollout. `d8bf0553` releases just the controlling reference before considering updates. Tests preserve the Pod, claim and unrelated owner. | Ship to avoid an unintended restart. Moderate risk. The released Pod occupies its ordinal without counting toward availability until relabeled or removed. |

### Local verification

On macOS arm64 with Rust 1.100.1, ten new regressions failed before
their fixes. The focused reruns passed 2, 7 and 12 budget and eviction
checks, 25 and 26 StatefulSet and queue checks and 129 scheduler, agent
and maintenance checks. These sets overlap. The full `dev/cargo test`
run on `50e1cbd7` passed 1,808 tests with five existing ignores.

Clippy flagged one new test assertion. Test-only `b7cd647b` uses
`expect_err` and the full suite again passed all 1,808 active tests. With
Rust 1.99.0 and warnings denied, 282 diagnostics remain. All match the
previous checkpoint by file and message. One redundant closure disappeared.

The committed compatibility archive passed 38 Python tests and the
working tree passed 42. The plan still assigns all 2,744 IDs exactly
once. With the pinned Darwin binary, both the offline selections and
dry-run JUnit matched 61 entries in 12 groups including repeats, plus
four conformance controls. These cover B06, B12–B16, the availability
and scheduling suites and selected subsets. The committed runner emitted
the same filters as the working tree for all 12 groups. Private logs are in
`target/spec13a/round3/`.

### Fedora amd64 · Kubernetes v1.37.3

The following runs used the pinned clients above, seed 137003 and one
Ginkgo worker. Each row records the driver and exact-selection checker
exit codes. Repeats and independent controls add no extra IDs.

#### Additional bundled baseline · `39f851cb`

A fresh three-node small fixture used the same release and shim hashes
as the previous checkpoint. B06 remained deferred. The host had another
guest, a one-minute load of 4.47, 25.81 idle CPUs out of 28 and CPU
pressure of 0.84% over ten seconds. Neither 343 nor 344 ran.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B12 · 1 | 112 | HTTP 429. Of 255 Pods created, 247 failed. Two reached Ready. Peak sampled namespace GET 3,937 ms. | 0 / 0 |
| B12 · 2 | 112 | HTTP 429. Of 241 created, 233 failed. Three reached Ready. Peak GET 2,821 ms. A failure reported `NodePorts`. | 0 / 0 |
| B12 · 3 | 112 | HTTP 429. Of 199 created, 191 failed. Three reached Ready. Peak GET 3,094 ms. The conflicting TCP port was 5555. | 0 / 0 |
| B13 | 145 | The first readoption timed out after 600 seconds. The set recovered the Pod only when cleanup scaled it to zero. | 1 / 1 |

All three budgets reported ten expected, nine required and zero
disruptions allowed. Between 25.31 and 25.82 CPUs were idle before
each attempt. In a separate ReplicaSet with four requested and two
Ready under quota, the budget reported two expected. At a 50% minimum
it required one healthy Pod and allowed a dry-run eviction (201).
Minima of 75%, 100% and absolute two gave 429. With no budget the
response was 201. Both Pod UIDs were stable.

In 145, nineteen snapshots showed the same set, Ready orphan and bound
10 GiB claim. Both selector labels matched. The test never reached label
removal. The p95 of 677 independent namespace GETs was 1.672 ms.
No guest kernel OOM was observed. Teardown exited zero, freeing the
three guests and all 11 ports. Private `REPORT.md`, `evidence/results.json`
and `CONTENTS.sha256` are under `/var/tmp/lk13a-pdb39.lyvWEErp/`.
Manifest SHA-256
`40f4ad7df8c1c47954dd0933fe4ea2dbd52ce5b3f1755aaf68406058437d9ef9`.

The cumulative result on `39f851cb` is 20 distinct passes and five
failures across 25 IDs. The three 112 passes count once. The four
open Service failures are unchanged.

#### Stock B12 and B13

A fresh kubeadm cluster matched the previous stock profile with Calico
VXLAN and the pinned upstream revision. Each Ubuntu guest had two vCPUs,
4096 MiB and a 32 GiB disk. Each run had a new driver and namespace.
The guest sizes and HTTP probes differ from the bundled runs.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B12 · 1 | 112 | HTTP 429 in 3.710 ms on the server. | 0 / 0 |
| B12 · 2 | 112 | HTTP 429 in 3.583 ms. | 0 / 0 |
| B12 · 3 | 112 | HTTP 429 in 3.839 ms. | 0 / 0 |
| B13 | 145 | The same Pod UID survived readoption, release and readoption with a dynamically bound local-path claim. | 0 / 0 |
| B12 integer maximum | 109 | HTTP 429 in 3.988 ms with one unavailable replica permitted. | 0 / 0 |
| Scheduling | 1097 | Three Pods shared host port 54321 on one node with distinct address or protocol. | 0 / 0 |

All four disruption attempts placed one Ready replica per node. Seven
remained Pending for a free port. Each budget reported ten expected,
three healthy, nine required and zero allowed. For 112 all 80 readiness
requests returned 200 within 14.79 ms. Mean host CPU idle was 84–85%.

The quota control kept the same two Ready Pods out of four requested.
Minima of 50% and 75% used four expected, required two and three
respectively and returned 429. Absolute one used two expected and
allowed one dry-run eviction (201). Teardown exited zero and removed
the guests, credentials and listeners. Private `findings.md`, `outcomes.json`,
`redacted.json` and `SHA256SUMS` are under
`/var/tmp/lk-stock-b12-b13.MnLYhSpG/evidence/`. Manifest SHA-256
`b6a0a1888eed98aa49a539fd74e5aa7d34d413fb8527bba75557d7a549d9bf78`.

#### Combined bundled build · `50e1cbd7`

The release used tree `5ea0773ad7350236b2f12472d16acc678d38e250`.
All 3,931 files and modes matched. The test-only follow-up changes
no release code. Both small clusters used the bundled defaults, crun
and three Ubuntu guests with one vCPU, 512 MiB and separate 8 GiB
system and data disks per guest.

```text
litek8s   59179abacea2c7891bab3a4b3a476b452858ff68d2c1b6934d5aba9d8e882ac8
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| Recurring scheduling | 131, 135, 137, 1089, 1090, 1093–1098 | All 11 passed, including Jobs, even spread, scheduling gates, affinity, taints, host ports and claim placement. | 0 / 0 |

On this separate fixture, 1097 placed three Pods on lk1 using two
specific TCP addresses and UDP on one of those addresses, all on port
54321. All were Ready together with zero restarts. This checks placement
only. The two `FailedScheduling` warnings were expected in 1093 and
1096. All 32 Pod UIDs and 11 namespaces disappeared. Teardown exited
zero and freed all guests and ports. Private `REPORT.md`,
`evidence/per-id.json`, `evidence/hostports.json` and `CONTENTS.sha256`
are under `/var/tmp/lk13a-sched50.0a5CgewD/`. Manifest SHA-256
`e79c1c1bc7faa14ca20467a8fd95e36b7cdb6245f1d5d76a5b2118c5dc3bec8b`.

On the other cluster, all three 112 runs used distinct namespaces.
Each watch recorded exactly ten Pods, three Ready, seven waiting for
TCP port 5555 and zero Failed. The 90% budget required nine healthy
replicas and permitted no disruption. All 377 budget GETs returned
200 with a combined p95 of 1.762 ms. The earlier baseline sampled
namespace GETs, so the timings do not establish a speedup.

The independent quota control matched stock. With four requested
replicas and two Ready, each Pod received 429 at a minimum of 50% or
75% and 201 at absolute one. All six dry runs preserved Pod UIDs and
budget status. In 145 the matching orphan regained its controller.
Removing labels removed the controlling reference. Restoring them
triggered a second readoption. Both the Pod and bound claim kept
their original UIDs.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B12 · 1 | 112 | Eviction denied with the budget cause. | 0 / 0 |
| B12 · 2 | 112 | Same refusal, no replacements. | 0 / 0 |
| B12 · 3 | 112 | Same refusal, no replacements. | 0 / 0 |
| B13 | 145 | Both readoptions and the release passed. | 0 / 0 |
| Scheduling | 1097 | The distinct host IP and protocol combinations shared port 54321. | 0 / 0 |
| Availability | 106–111, 113–119 | All 13 other disruption tests passed, including 109 with an integer maximum and the unhealthy Pod policy controls. | 0 / 0 |
| Availability | 102, 103, 105, 144, 149 | Deployment cleanup, progress and ownership, StatefulSet availability and partitioned updates passed. | 0 / 0 |
| B14 | 0, 3, 5, 7 | The reflector incorrectly synchronized with an empty store. Both list comparisons failed. The metadata informer failed 301 comparisons in 30.13 seconds. | 1 / 1 |

All four separate conformance controls passed. They exercised blocking
eviction until a budget change, recreation after node admission failure,
distinct host IPs and protocols and the wildcard conflict. Neither B06
case started. Host CPU idle was 94.56% against a 95% gate. CPU and I/O
pressure averaged 1.63 and 0.16 over ten seconds. The gate returned 2
with no other VMs or builds detected.

The initial B14 run produced 20 successful Secret creates, five GETs,
three LISTs and two WATCHes. The counters do not identify individual
query parameters or establish a fallback. The setup used `./env` after
an incorrect shell lookup and repeated a display check after exit 141.
Both corrections preceded live testing. Teardown exited zero. All 11
ports were released, with zero guest OOM kills. Private `REPORT.md`,
`evidence/final/lanes.csv`, `evidence/final/B14-request-evidence.txt` and
`CONTENTS.sha256` are under `/var/tmp/lk13a-50e1cbd7.NL59Sius/`.
Manifest SHA-256
`789502c4b00b56acf4e7834e13c1c0e3c41c87b7f0543608e79e0e164cdd53ec`.

A fresh small cluster reproduced B14 on the same binaries. All 60
synthetic list items matched their individual JSON GETs including
timestamps and type fields. The 16 watch probes each completed within
6.272 ms. The server used JSON even on protobuf requests. A Table watch
returned five Tables with repeated headers followed by a Secret bookmark.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B14 list and informer recheck | 3, 5, 7 | Both comparisons failed. The informer synchronized but failed all 301 comparisons. | 1 / 1 |
| B14 reflector recheck | 0 | After rejecting five Tables, the reflector unexpectedly reported synchronization. | 1 / 1 |

Teardown removed all guests, credentials and listeners. Private
`REPORT.md`, `evidence/differences.json` and `CONTENTS.sha256`
are under `/var/tmp/lk13a-watch50.5zf8JN3A/`. Manifest SHA-256
`9316a4d144ab1fabe42be2105125d07cce8e0aceb379ce562b21c5690c88ad55`.

### Third checkpoint

On `50e1cbd7`, **31 of 35 distinct IDs passed**. The 19 availability
and 11 scheduling cases all passed, as did 145. The repeated 112 and
1097 successes count once each. Four B14 failures left 2,713 IDs open,
including 2,709 with no live attempt on this build.

## 2026-12-28 · WatchList and typed clients

#### Stock B14

The same pinned stock profile and seed ran in a new kubeadm cluster
with three two-vCPU, 4096 MiB guests.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | The reflector rejected Tables without reporting sync. Both list comparisons and the metadata informer passed. | 0 / 0 |

Raw JSON Secret list items omitted the type fields. Partial metadata
list items retained them. Both initial streams returned five additions
followed by a bookmark. Only the first Table had column definitions.
The bookmark marker was inside the row object. Teardown exited zero
and removed all owned resources. Private `findings.md`, `summary.json`,
`redacted.json` and `SHA256SUMS` are under
`/var/tmp/lk-stock-b14.Eft1Ea9q/evidence/`. Manifest SHA-256
`79dd15535d426a0f042e7c399ede07ccc5f97fb0aa1cf2a3e37e415661b4a566`.

### Findings and shipping decisions

A standalone client-go v0.37.3 experiment with the same data, names and
resource versions reproduced both [list comparisons](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/watchlist.go#L140-L205).
The decoder clears the type of the top-level object. Nested items kept
their type fields, so the decoded list differed from a sequence of
GETs. Removing just those fields from the list entries restored equality
for both typed clients. The [metadata client](https://github.com/kubernetes/client-go/blob/v0.37.3/metadata/metadata.go#L220-L265)
requests protobuf first. Its typed items omit type fields.

| Investigation | Evidence and fix | Impact and regression risk |
| --- | --- | --- |
| B14 · 0 | A reflector that rejected every Table could still accept a raw Secret bookmark and report an empty cache as synced. `3205acbc` wraps the bookmark in the [negotiated Table](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/watchlist.go#L490-L503), preserving the marker and revision on the row. | Ship to prevent decisions based on a false empty snapshot. Low risk. Table clients must read the row. Errors still use Status. |
| Table control · 2 | Every row repeated the schema. `52ea94cb` sends headers once per stream and null on later events. Two independent watches verify the reset. | Ship for compatibility and lower traffic. Low risk. Consumers must keep the first header. |
| B14 · 3 | `296fee1f` omits item type fields for built-in lists when serving a protobuf-first request over JSON. Tests preserve nested data keys, the list envelope and individual object types. | Ship for controller cache comparisons. Moderate risk. Some clients may rely on explicit item types. Noncontiguous type fields add work to list serialization. |
| B14 · 5, 7 | `c5f33aed` applies the typed projection to PartialObjectMetadataList. A regression compares list entries with watch metadata and checks the absence of Secret payloads. | Ship for metadata informers. Low risk. JSON-first metadata requests still receive explicit types. |

On `c5f33aed` the server still sent JSON. Only an unweighted first
protobuf media type selected the typed projection. Clients preferring
JSON still received explicit types on ordinary built-in list items.
Stock omitted those fields. Full custom objects and separately decoded
watch events kept their types.

On macOS arm64 all four new tests failed before their fixes. The
successive focused runs passed 29, 30, 31 and 43 checks. On `c5f33aed`
all 1,812 active Rust tests passed with five existing ignores. Clippy
still reported the same 282 diagnostics. Eight more offline selections
matched both runners, the pinned binary and dry-run JUnit, covering
47 entries with repeats.

A local client-go v0.37.3 control used a disposable loopback API server
from this checkout. Five created Secrets matched the typed list. Five
metadata GETs matched the metadata list. The informer issued one initial
watch and no fallback list. Its store matched before and after an update
that changed the resource version. This control exercises the JSON
fallback separately from the Linux suite.
The pinned Darwin kubectl printed one header and all five rows while
watching a ConfigMap list followed by four live creates.

### Fedora amd64 · Kubernetes v1.37.3

#### Bundled · `c5f33aed`

The candidate tree was `b621dcfe9c441f99960b17af65e0bc60481d992e`.
The three guests matched the new release built with Rust 1.100.1,
musl and PGO. The small bundled configuration, clients, seed and
worker count were unchanged.

```text
litek8s   4555fec62f82d6aeec8f7b637c962db07b84d2ad7399c2e55253f9465ff1bc42
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | 0, 5 and 7 passed, including the live update. Case 3 still failed at `watchlist.go:153`. | 1 / 1 |
| Streaming controls | 1, 2, 4, 6 | Standard reflector rejection, Table streaming, dynamic list and typed informer passed. | 0 / 0 |
| Media negotiation | 82–85 | All four watch and error combinations passed. | 0 / 0 |
| B12 | 112 | Ten distinct Pods, three Ready, none Failed and one 429. | 0 / 0 |
| B13 | 145 | Both UIDs stayed unchanged through release and both adoptions. | 0 / 0 |

ID 0 now observed ten seconds without false synchronization. The
independent checks passed 247 assertions, including the header reset
and the location of the bookmark marker. B06 returned 2 with five
other guests, 25.06 idle CPUs and excess pressure. Neither case ran.

After the upstream groups the host LAN hub and image mirror exited.
The supplemental probe stopped at its ownership check. The helpers
were restarted on the same free ports and identities reverified before
the probe. Teardown exited zero, freeing all 11 ports. No guest OOM
kills were recorded. Private `REPORT.md`, `evidence/final/outcomes.csv`,
`attempts/ID3-diagnostic-01/comparison.json` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-c5f33aed.EC5ykW0X/`. Manifest SHA-256
`470d19c9ef802f64c2700f36f304bd93bce69f13b6939f2ae02bed1568e78845`.

A second fresh cluster used the same hashes and bundled defaults.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| Scheduling | 131, 135, 137, 1089, 1090, 1093–1098 | All 11 passed. Three port-sharing Pods were Ready together on lk1 for 1.896 seconds. | 0 / 0 |
| B12 repeat 1 | 112 | Ten Pods, three Ready, seven Pending, no failures or replacements, one 429. | 0 / 0 |
| B12 repeat 2 | 112 | Same placement and denial. In both runs the budget reported ten expected, nine desired, three healthy and zero allowed. | 0 / 0 |
| Remaining availability | 102, 103, 105–111, 113–119, 144, 149 | All 18 passed. | 0 / 0 |

B06 returned 2 again with other guests, builds, tests and pressure.
Teardown exited zero and freed the guests and 11 ports. Private
`REPORT.md`, `evidence/112-details.json` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-schpdb-c5.s1z0gMpv/`. Manifest SHA-256
`4acf1117f9002f86df47878691b976e6fa0f4828f0f2130bd6bfff9bfb5f7a1a`.

Across both clusters on `c5f33aed`, 42 of 43 distinct assertions passed.
The failed B14 group retained its nonzero result. Only 39 distinct IDs
had a fully successful group and checker.

### JSON client follow-up

The [test framework](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/framework.go#L649-L654)
explicitly selects JSON for the client in case 3. The first local
control used the default preference for protobuf. A second control
using the framework settings failed the typed CREATE versus LIST
comparison. On Fedora the five objects matched in order, UID and data.
After decoding, only the extra `kind` and `apiVersion` differed.

**Ship `a14df2be`** for JSON controllers that compare core v1 items.
Ordinary core lists now carry type information on the envelope for
either client preference. Moderate risk. Raw API consumers must derive
the type from the collection. The change preserves JSON partial metadata,
custom objects, grouped JSON responses including DRA, nested payload
fields, single-object reads and watches. It adds a top-level scan when
type fields are separated by other fields.

With this correction all 98 focused tests passed. Both client-go
configurations agreed on all five Secrets, metadata and a subsequent
update. The pinned kubectl displayed all five ConfigMaps under a
single header and exported them with their kind, version and data.

A second loopback check paged through seven of eleven ConfigMaps and
seven of eleven PersistentVolumeClaims selected by label. The stored and
projected paths each returned four pages of two, two, two and one for
both client preferences. Each collection kept one resource version.
The UIDs and contents agreed with GET after removing the top-level type
fields, including the nested `kind` and `apiVersion` keys in user data.

The first full Rust run on this revision passed 1,700 library tests
but the private Docker socket restart test reported the temporary
socket still in use. It passed alone and the full rerun passed all
1,812 active tests with the existing five ignores. The initial socket
failure remains unexplained. Clippy had the same 282 diagnostics.

#### Bundled · `a14df2be`

The combined tree was `c746a636f68d6b1dc28f235d94015b27d872314c`.
All 3,931 tracked files and modes matched. The release used the same
Rust 1.100.1 musl PGO build. Each fresh cluster used three Ubuntu
KVM guests with the bundled defaults and crun, one vCPU, 512 MiB
and two 8 GiB disks per guest. The clients, seed 137003 and single
worker were unchanged.

```text
litek8s   2cb4398ebd57e661291bb43e433d4ad660116f64ea7d771c29131e9e33d1cd24
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | The reflector rejected the Table stream without false synchronization. Both list comparisons and the metadata informer passed. | 0 / 0 |
| Streaming controls | 1, 2, 4, 6 | All four controls passed, including the dynamic client and the typed informer. | 0 / 0 |
| Media negotiation | 82–85 | All four watch and error combinations passed. | 0 / 0 |
| B12 | 112 | The eviction was denied with the budget cause. | 0 / 0 |
| B13 | 145 | The Pod stayed Running through both adoptions and the release. The Pod and bound claim retained their UIDs. | 0 / 0 |
| B14 · isolated repeat | 3 | The JSON client matched all five Secrets again. | 0 / 0 |

In the isolated run of 3 the server recorded five Secret creates, one
LIST and no Secret GETs or watches. Both runs passed the query and
equality assertions. All 247 supplemental checks passed on 46 requests.
The 37 streamed events included two Table bookmarks with the end marker
in the row. Each Table stream sent one header. JSON partial metadata
retained explicit types. All four request preferences preserved nested
keys in the Secret data. Case 112 produced ten distinct Pods, three
Ready and zero Failed, with one HTTP 429.

The image mirror answered on the second readiness poll. B06 returned
2 with five other guests, 94.72% idle CPU and elevated pressure.
No guest OOM kills or service restarts occurred. Teardown exited zero
and freed the guests, credentials and 11 ports. Private `REPORT.md`,
`evidence/final/outcomes.csv`, `evidence/final/query-assertions.csv`,
`evidence/final/watch-events.csv` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-a14df2be.w7am46Da/`. Manifest SHA-256
`cc6fad09d8be249c6f8ed8b27083742a026dba75d8bc425b6567bd8d50be651b`.

The second cluster used the same server and shim.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| Scheduling | 131, 135, 137, 1089, 1090, 1093–1098 | All 11 passed. In 1097 all three port-sharing Pods were Ready together on lk1 for 1.849 seconds. | 0 / 0 |
| B12 repeat 1 | 112 | Ten unique Pods, three Ready, seven Pending, zero Failed, no replacements and one eviction denied with 429. | 0 / 0 |
| B12 repeat 2 | 112 | Same counts and denial. In both runs the budget reported ten expected, nine required, three healthy and zero disruptions allowed. | 0 / 0 |
| Remaining availability | 102, 103, 105–111, 113–119, 144, 149 | All 18 passed. | 0 / 0 |

The last B06 capacity check returned 2 with another guest, insufficient
idle CPU and elevated CPU and I/O pressure. Neither 343 nor 344 ran.
All 574 observed UIDs had corresponding deletion events. Teardown
exited zero and released the guests, disks, credentials and 11 ports.
Private `REPORT.md`, `evidence/112-details.json`,
`evidence/B06-final/capacity/gate.json` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-schpdb-a14.ep7EmqiG/`. Manifest SHA-256
`b0695544c2779dc9f9ca286df8dbf33c8a25726bc9d45ca48d1ba59c9b3b9cf7`.

### Fourth checkpoint

On `a14df2be`, **43 distinct IDs passed in 46 executions** on two
bundled clusters. These were 19 availability cases, 11 scheduling cases,
145, 0–7 and 82–85. Case 112 ran three times and case 3 twice. There
were no failed or skipped selections, unplanned retries or accepted
exclusions. **2,701 IDs remain open** without a live result on this
build. Earlier runs, stock comparisons and supplemental checks contribute
no additional passes. The four conformance controls ran on `50e1cbd7`.
The separate 462-case conformance gate still needs a full run.

## 2026-12-28 · Bound CSI volumes and device claims

### Placement, quota and status decisions

| Group | Reproduction and change | Shipping assessment |
| --- | --- | --- |
| B15 · 1120, 1121 | The scheduler rejected every node missing the driver for a bound PV. In `1f29e5da` only a CSIDriver with `preventPodSchedulingIfMissing: true` requires registration. Tests cover omitted, false and true policies, partial deployment, volume affinity and attachment. | Ship for workloads placed before plugin startup. Moderate risk. A Pod can reserve capacity while it waits for a mount. Prefer eligible registered nodes. Keep delayed provisioning and actual attachment and mount checks. |
| B15 · 1122 | A driver mismatch and a topology conflict gave the same generic message. `267dd8a4` names the missing driver in the event and condition. Registering the right driver unblocks the Pod and creates one attachment. | Ship for operators diagnosing stalled Pods. Low risk for clients parsing event text. No eligibility change in this commit. |
| B16 · 59 | One claim consumed zero devices. A second request could exceed the class budget. `344320c1` charges requests until removal, including the maximum per class for alternatives and 32 for `All`. | Ship to enforce device budgets before allocation. Moderate risk. Existing claims can consume headroom even for a class that an alternative never uses. |
| B16 · 59 mutation control | An admission policy raised the device count from one to two after a limit of one had been checked. `ccf1cbff` checks the final claim. The increase returns 403 without writing. The reverse mutation succeeds. | Ship to prevent overcommit and false denials. Low risk. Mutators see an initially over-limit create. No extra charge on status updates. |
| B16 · 965, 966 and control 982 | A complete network pool yielded no devices because the scheduler required a fixed node name. `9cc60272` intersects the selected slices’ requirements per claim. Tests cover malformed exclusions, exclusivity, reuse and fixed-node binding. | Ship to unblock eligible consumers. Moderate risk from wider reuse and additional selector checks. Preserve the network selector for authorization. All-node and per-device topology remain outside this scheduling profile. |
| B16 · 967, 965, 966 | A typed client omitted empty lists and the server rejected the allocation as changed. `370c4bba` accepts omission of empty `devices.config` and `config[].requests` in the allocation and keeps the stored value. | Ship so authorized drivers can report health. Low risk. Tests still reject changes to opaque data and named requests and verify driver permissions and reservations. |

The [CSI tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_limit_scaling.go#L45-L145) exercise [the scheduler's opt-in check](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/scheduler/framework/plugins/nodevolumelimits/csi.go#L365-L390).
The [quota test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/resource_quota.go#L509-L551) uses the [claim evaluator](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/quota/v1/evaluator/core/resource_claims.go#L225-L294).
Compare the [slice builder](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/utils/builder.go#L745-L782) and the [network](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3844-L4068) and
[node-local](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L4219-L4293) permission checks with the [supported DRA profile](../dra.md).

### Local verification

All 11 regression tests observed failing during development passed in
the combined build. With Rust 1.100.1, `dev/cargo build` succeeded and
`dev/cargo test` passed 1,823 tests with five pre-existing ignores.
With `--features ui-client`, 1,939 passed with six existing ignores.
Clippy 1.99.0 with `--features ui-client --all-targets -- -D warnings`
still failed. The 282 diagnostics matched the previous run by file,
message and count. Python compatibility tests passed in the workspace
(42) and committed archive (38). Both copies produced identical filters.
Pinned list-only selection and both JUnit phases matched 85 test
appearances in 22 groups including B06, B15, B16, B51, E01, E02,
subsets and recurring suites.

An isolated checkout API with RBAC charged one claim and two devices,
denied the next request and returned to zero on deletion. The first
supplemental run then hit a stale Node resource version in the fixture.
After fetching the current Node, the repeat bound two Pods and reserved
one local and one network device. The v0.37.3 Go client wrote and read
back both statuses twice with unchanged allocations and reservations.
Five unauthorized writes returned HTTP 422. This check used a synthetic
Node and exercised no device preparation.

### Stock comparison on Fedora

Three Ubuntu 24.04.5 KVM guests ran kubeadm v1.37.3
(`f81a9c5f95912fd97b7c8aa4966301aeae84a253`), containerd 2.3.8,
runc 1.5.3 and Calico v3.33.1 VXLAN. Each had 2 vCPU, 4 GiB RAM
and a 32 GiB disk. The stock profile differs in size and runtime from
the bundled fixture. Compare behavior only. Driver registries were
empty. All runs below used the pinned v1.37.3 clients, seed 137003
and one worker.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B15 | 1120–1122 | All 1 GiB volumes bound before Pod creation. Omitted policy defaulted to false. Both permissive cases scheduled on lk2. True produced the expected missing-driver event across three nodes. | 0 / 0 |
| B16 | 59 | Both object count and gold device usage went from zero to one and back to zero. | 0 / 0 |
| B16 | 965–967 | Network devices on lk3 denied node and status-only writes with 422. The controller wrote and read back status under two grants. The associated node on lk2 did the same for its local device. | 0 / 0 |

All three status cases reached allocation and reservation. Preparation
reported the unregistered driver as expected. Teardown exited zero and
removed guests, tunnel, disks and credentials. All three live checks
passed again. Private `evidence/redacted.json`, `evidence/outcomes.json`
and `evidence/SHA256SUMS` are under `/var/tmp/lk-stock-b15-b16.3AjlWKmP/`.
Manifest SHA-256
`929207a51d5ab085c1a5e3c2beeb415897f17a84b706a35f53f6cff4fa88167a`.

### Additional bundled baseline · `a14df2be`

Two fresh clusters reused the verified server and shim from the
[fourth checkpoint](#fourth-checkpoint). Each used three Ubuntu KVM
guests with 1 vCPU, 512 MiB RAM, 8+8 GiB disks, crun 1.14.1, local-path
as the default class and no external drivers. B06 returned 2 at 22:23 UTC.
There was one other guest, 94.81% idle CPU and a ten-second CPU pressure
average of 1.54. Neither rollout started.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B15 | 1120–1122 | All three hit five minutes. The first two Pods stayed unassigned. The third was correctly blocked but the event blamed topology or registration without naming the driver. | 1 / 1 |
| B16 | 59 | In 305 seconds, 60 reads showed one claim and zero gold devices. | 1 / 1 |
| B16 | 965–967 | 965 and 966 could not schedule in 82 seconds each and never reached the authorization check. 967 reserved its device on lk1, then got 422 for an immutable allocation on the first status PUT. | 1 / 1 |

B15 kept the static volumes bound in all 448 active samples. There
were no attachments or matching mounts. A separate Pod ran without a
PVC. Four more Pods using a bound volume reproduced the generic event
with no CSIDriver, empty spec, false and true. The first mirror poll
failed and the next succeeded. The post-run inventory check failed.
Three nondefault StorageClasses and three released PVs remained.
Removing the six test objects by UID and resource version restored
the original fixture. Private `REPORT.md`, `attempts/B15-01/b15-cases.json`
and `CONTENTS.sha256` are in `/var/tmp/lk13a-b15-a14df2be.YNRnGkqZ/`.
Manifest SHA-256
`d9411d03b2cff6771fb74ac64f74ea780bf6f91488136e248f5a9d1d31017e90`.

B16 independently accepted over-quota requests. Naming a node on
the slice restored placement. The original 967 request body was
unavailable. Two authorized identities each received 200 retaining
`config[0].requests: []` and 422 omitting it. The wrong node received
a distinct permission denial. Private `REPORT.md`,
`attempts/controls-01/direct.jsonl`, `evidence/B16-*-01-results.json`
and `CONTENTS.sha256` are in `/var/tmp/lk13a-b16-a14.mdAvlwbq/`.
Manifest SHA-256
`3e43a5aad840e9eaf18f378543cf579b66b65f2c1bb3b9dd98c0fb04656c2898`.

Both teardowns succeeded and each released 11 ports. Including these
attempts, `a14df2be` passed 43 of 50 distinct cases in 53 executions.

### Fedora amd64 · `1f29e5da`

The Rust 1.100.1 musl PGO release used tree
`b99bd0aac99c22238059e48c9558dfcb5d0d4bab`. Three fresh bundled
clusters used the baseline guest sizes, runtime and default integrations.
Separate clusters used the CSI and proxy extensions below. Each checked the
server and shim against the release. The private build receipt
`/tmp/lk13a-1f29e5da-artifacts.location` has SHA-256
`cab2421f42b2f575ee341913b20219f0c2eab88371081343bdffef104f04ff47`.

```text
litek8s   42de383598fbb799efcac61b188f271af681248582f422afd3fca3105b0694de
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B15 | 1120–1122 | Both permissive cases scheduled on lk1. The required event named the absent driver. The third Pod remained unassigned until deletion of the opt-in CSIDriver. All waited for attachment with no registration, attachment or mount. | 0 / 0 |
| Scheduling | 131, 135, 137, 1089, 1090, 1093–1098 | All 11 passed on a second cluster. | 0 / 0 |
| Storage | 155–158, 2567–2571 | All nine passed, including PVC protection and rejection of a second Pod using a deleting claim. | 0 / 0 |

The upstream B15 test creates a class and a static volume for an absent
driver. Three classes and three released volumes were still present
after 180 seconds. The scheduling cases left one Retain volume. Teardown
removed only the seven verified test objects using ownership and version
checks. Storage left no resources. Both clusters and their client guests
were removed and all ports released. Private `REPORT.md`,
`evidence/results.json` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-1f29e5da.tsO7bRQY/`. Manifest SHA-256
`d82bd92ff3642f7c008650059631f294a9be02c0513a18504c4d2b2ce67de998`.

#### Device claims without plugins

An interruption after offline selection occurred before any live case.
The resumed run used the same verified release and four selections.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| B16 | 59 | Both quota counters followed the claim lifecycle. | 0 / 0 |
| B16 | 965–967 | The upstream node denial, controller and local node status assertions all passed. | 0 / 0 |
| DRA | 968, 975, 978–982 | All seven passed. The [long-name case](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3779-L3789) passed in 4.13 seconds after selector support, without changing name generation. | 0 / 0 |
| B51 | 935, 964, 969, 970, 972–974, 976, 977, 988 | All ten remaining cases passed, including per-node permissions and object count quota. | 0 / 0 |

Passing JUnit omits intermediate HTTP bodies and allocation details.
The supplemental typed-client checks above cover those values.
This cluster had no node driver and makes no device preparation claim.
All workloads cleared, no OOM kills or service restarts occurred and
teardown released all guests and 11 ports. Private `REPORT.md`,
`evidence/case-results.csv` and `CONTENTS.sha256` are under
`/var/tmp/lk13a-dra-1f29.FSW4m3RS/`. Manifest SHA-256
`30dc598dc71df69eb9c533a011b1cc37d64cd3d17a5017c5acce98f68a0ccbce`.

#### Registered CSI drivers

The extension used three Ubuntu 24.04.5 KVM guests, 2 vCPU, 4 GiB RAM,
48+8 GiB, crun 1.14.1 and no swap. The default hostpath 1.15.0 driver
was registered on lk2. All seven PVs used the upstream tests’ own
hostpath 1.17.1 drivers. Local-path was nondefault.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| CSI lifecycle · E01 | 1309, 1311, 1329, 1330, 1339 | Directory and file subpaths, size and content verification, persistence and two-volume recreation passed. The same 51 bytes survived both Pods in 1330 with two publish and unpublish cycles. | 0 / 0 |
| E02 control | 1299 | The second Pod received FailedMount while the first held the claim and started after deletion. The wrapper received SIGTERM during cleanup. | Interrupted |

For 1299 both e2e and live verification exited zero. The wrapper exited
143 without recording the harness exit, so retain this as an interrupted
attempt. Its earlier pass remains useful for triage. Both offline replays
matched. PVC cleanup took up to 86.054 seconds. All test resources,
mounts, guests, disks, credentials and ports cleared. Private
`evidence/redacted.json`, `evidence/csi-*/run/report/` and
`evidence/SHA256SUMS` are under `/var/tmp/lk-e01-csi.lPmd3kQf/`.
Manifest SHA-256
`8ff257a18fb1af65e84d63b92cace1f252f86cf907adfbf2f1c15adbbda1e655`.

#### External kube-proxy recovery

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| E31 | 468 | The [original test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1207-L1238) created two Services and replaced all three kube-proxy Pods. Both Services recovered. Independent ClusterIP HTTP traffic worked from every node before and after replacement. | 0 / 0 |

The prior skip required deletable kube-proxy Pods. Start three fresh
small guests with crun and bundled networking, setting
`--service-dataplane=external` everywhere from startup. Confirm the API,
node annotations and absence of built-in Service chains. Run a
`kube-system` DaemonSet labeled `k8s-app=kube-proxy` with the
[external forwarding configuration](../kubernetes-integrations.md#external-service-forwarding),
dedicated proxier permissions, direct API access, iptables mode and
`10.42.0.0/16`. The v1.33.13 amd64 image manifest was
`171a0f7b9dc6ee8887456ace20d2bd4a278ea1656c6d029d4d1a750d9af949dd`.
All six proxy instances synchronized ServiceCIDRs. The driver labels
the provisioning profile bundled. Credit this result only to E-proxy.

The private LAN helper stopped during setup. Both it and the image
mirror were restarted before checking traffic. The live test ran once in 36 runner
seconds. Teardown removed guests, credentials and helpers and released
all ports. Private `REPORT.md`, `proxy.yaml`, `evidence/replacement`,
`attempts/test-01/out/report/` and `CONTENTS.sha256` are under
`/var/tmp/lk468.ApORqfZ4/`. Manifest SHA-256
`b02506cadec9408c68d469d0d10142128381b9676b6cbb158db6eec28a0f1ad9`.

### P0 storage follow-up

Run only failed or skipped cases and the specific controls needed to
evaluate a change. Save the full suites for the final run. The following
checks used the same v1.37.3 tools, seed 137003 and one worker. The
individual selections for 1211, 1212, 1300 and 468 and the combined
selection for 1211 and 1212 matched both dry JUnit phases.

| Group | Reproduction and change | Shipping assessment |
| --- | --- | --- |
| E04 · 1211 | Two local regressions reproduced cleanup RPCs for an unstaged volume and a spurious second consumer. `ef400e19` retires the new journal entry only after a [definitive stage error](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_client.go#L899-L922). | Ship to avoid unnecessary driver calls and blocked cleanup. Moderate risk if a driver reports failure while still doing work. A previous intent, a visible mount, a failed inspection or an uncertain error preserves recovery. |
| E02 · 1300 | An occupied claim returned early before the [priority handoff](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/readwriteoncepod.go#L134-L188) could be evaluated. `c6a54670` checks whether all lower-priority holders can be displaced on the same eligible node. | Ship to enable priority failover. Moderate risk of interrupting a running writer. Require driver registration, valid claim identities and confirmed release. Keep equal priority, Never, placement constraints and unrelated Pods protected. |

The 25 CSI agent tests covered restart, shared staging and a successful
stage after three timeouts. The 123 scheduler and CSI controller tests
included a failed nomination before the fix. Two further regressions
caught eviction despite a missing driver or stale claim UID during
development. All 12 focused checks passed together on `c6a54670`.

#### Single-writer baseline · `1f29e5da`

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| E02 | 1300 | The priority-1000 Pod with PreemptLowerPriority waited 300 seconds without nomination or disruption of the priority-0 owner. All 15 samples showed contention. | 1 / 1 |

The fresh CSI extension used hostpath 1.17.1 on lk3 and the fixture
driver on lk2. Cleanup deleted the owner after the assertion failed.
The first mount was unpublished 61 ms before the second was published.
The new Pod then ran. All test resources, mounts and guests were
removed and ports released. Private `evidence/redacted.json`,
`evidence/trace.json` and `evidence/SHA256SUMS` are under
`/var/tmp/lk-e02-1300.afzaXrra/`. Manifest SHA-256
`7b088c10f419db36ee2e6fb0c4cc6931eda571116fbeb4823491c75cc8320271`.

#### Mock CSI baseline · `1f29e5da`

The first capacity check returned 1 when a compiler appeared. A
capacity-only wait ended with 143 after 45 samples. Neither launched
the test. The next check passed. During the single live invocation the
proxy failed its hostPath check. Creating the missing empty, root-owned
`/var/lib/kubelet/pods` directory on the three disposable small guests
allowed registration. The test used only the embedded upstream mock.

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| E04 | 1211, 1212 | 1211 returned InvalidArgument twice and then unexpectedly unstaged. In 1212 three DeadlineExceeded responses were followed by 146 successful stage and publish pairs. The Pod never reached Running in 300 seconds. | 1 / 1 |

The 429 RPC records agreed between JUnit and the e2e log. In 1212 all
1,220 journal samples showed directories without mounts at the staging
or target paths. Cleanup successfully unpublished and unstaged. The
[upstream mock](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
records a path. The [proxy manifest](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-proxy.yaml#L109-L114)
explains why no mount appears. Retain the [node mount check](../../src/kube/agent/csi/subpath.rs#L37-L61).
Allowing a workload to write into an ordinary directory could lose data.
Revisit 1212 when the fixture can combine injected stage timeouts with
an actual publish mount.

The run cleared its resources and all guests and 11 ports. Private
`REPORT.md`, `redacted.json`, `attempts/E04-03/out/report/` and
`CONTENTS.sha256` are under `/var/tmp/lk13a-e04-1f29e5da.JpFNGepc/`.
Manifest SHA-256
`7e712143c397ed4af071da5b453ab02967af74bbaddc9d80f37e27227db6d751`.

#### Mock CSI retest · `ef400e19`

Two fresh small fixtures used the same profile and verified release
tree `c54bae8ecf6b7787b4a294eb6a9c739ea90e661f`.

```text
litek8s   60505580dd47c43d503998fdf6879c29a7b8e05021bd85ec54662ae1b5329526
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| E04 | 1211, 1212 | 1211 passed. 1212 repeated three deadlines, 146 successful stage and publish pairs, no visible mount and a 300-second wait for Running. The pair failed. | 1 / 1 |
| E04 isolated | 1211 | Passed again. In both attempts two InvalidArgument responses triggered zero publish, unpublish or unstage calls. | 0 / 0 |

The first observer failed during setup of the pair. Its replacement
captured all workload volume RPCs and matched the upstream failure
log. The independent observer exited zero. In 1212 the waiting message
reported the mount error. Neither Events API showed FailedMount.
Investigate event reporting separately with a driver that fails a
real mount. This did not cause the wait for Running.

Both fixtures and 22 port allocations were released. All 9,431 entries
in the manifest verified. Private `REPORT.md`, `attempts/E04-01/out/report/`,
`standalone/attempts/E04-01/out/report/` and `CONTENTS.sha256` are in
`/var/tmp/lk13a-ef400e19.3oURnX3x/`. Manifest SHA-256
`1130fe09081cb9f78a41bb015d7b08c9748f056d3e719dbe66fee6d98c725071`.

#### Single-writer retest · `c6a54670`

The Fedora release matched Git tree
`5fef042898b3893c4280e6de17e0c892e4ea6905`, verified locally against
`c6a54670`. The transfer included the source patch, without commit
metadata. All three new guests matched the Rust 1.100.1 musl PGO server
and the unchanged shim. The same CSI extension ran only the serial case.

```text
litek8s   bcad2bb278dd5c4c6b47cfc2ad95ece29647ba4b15d98ca6da3a15ccfe821215
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Group | IDs | Observations | Driver / checker |
| --- | --- | --- | --- |
| E02 | 1300 | Priority 1000 preempted priority 0. The recreated lower-priority Pod waited for the new owner to be deleted before running. | 0 / 0 |

The test deployed its own driver on lk2. Three consecutive publish
and unpublish cycles and guest mount observations showed no simultaneous
writers. PVC deletion took 86.055 seconds. The PV was released and
deleted. All resources and guests were removed. Private
`evidence/audit.log`, `evidence/1300/run/report/` and `CONTENTS.sha256`
are under `/var/tmp/lk13a-c6a54670.uMWMuHqd/`. Manifest SHA-256
`8f4abb2a103dee84f5fddd45aee70fab60756ecc1ad905186d9a021a3cfcb6a0`.

#### Rollout capacity

At 23:43 UTC the B06 gate for 343 returned 2. Three other guests were
present. Idle CPU was 93.48%, one-minute load 2.58 and ten-second CPU
pressure 1.43. No guest was created for the rollout. Case 344 already
has a historical pass and was left out of triage. Private
`evidence/B06/initial/gate.json` and `CONTENTS.sha256` are in
`/var/tmp/lk13a-b06-343.NiIg6466/`. Manifest SHA-256
`e1d0b8e59a541b9e61712e296e3adccb45d5624ab8ec863ced135eacf24dc262`.

### Fifth checkpoint

**906 of 2,744 cases have a verified pass across litek8s revisions.**
Set those aside during diagnosis. The campaign has 158 distinct passes.
Of these, 113 overlap the [861 credited historical passes](../../compat/NONCONFORMANCE.md)
and 45 add new evidence. This includes 54 of the first 69 checks.
Case 1534 remains unverified because its original run bypassed
provisioning. The interrupted attempt at 1299 adds no campaign pass.

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 763 | 407 | 1,170 |
| Extended | 143 | 156 | 299 |
| Planned subtotal | 906 | 563 | 1,469 |
| Review | 0 | 1,275 | 1,275 |

Among cases without a pass, **89 planned P0 cases** previously failed.
A further 99 P0 cases with failures or skips need review before
selection, including 81 skips. These counts use the assessed amd64
outcome and completed live campaign reports, counting each ID once.
A capacity check, a stock comparison or a dry selection adds no pass.

For build-specific verification, `1f29e5da` passed 50 cases, failed
1211, 1212 and 1300 and had one interrupted attempt at 1299.
`ef400e19` passed 1211 independently and still failed 1212.
On `c6a54670` the only live case was 1300. It passed.
**2,743 IDs remain unverified on that build.** No skips or exclusions
have been accepted for release.

## 2026-12-29 · Pod admission, client certificates and supplemental groups

Only P0 failures and skips were selected. The pinned v1.37.3 binary
matched the catalog and dry JUnit names for each selection below, with
seed 137003 and one worker. Live comparisons used isolated x86-64 Ubuntu
KVM guests on Fedora. Bundled runs used three crun nodes, each with one
vCPU, 512 MiB and separate 8 GiB system and data disks. Stock runs used
three kubeadm nodes, each with two vCPUs, 4096 MiB and 32 GiB of disk.
Exit pairs give the driver and exact catalog check, in that order.

### Baselines and controls

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| Stock v1.37.3 | 169 | The administrator approved the request. The issued certificate authenticated the second request as `tester-csr`. | 0 / 0 |
| Stock v1.37.3 | 832, 833 | Both Pods failed as expected, with `PodOSNotSupported` and `OutOfcpu`. The scheduler and node observed generation 1. | 0 / 0 |
| Stock v1.37.3 | 902–904 | All nodes advertised support. Status and `id -G` agreed. Strict omitted 50000 and kept 1000 and 60000. | 0 / 0 |
| `c6a54670` | 169 | Creation and approval succeeded. Issuance timed out. | 1 / 1 |
| `c6a54670` | 832, 833 | 832 stayed Pending with `CreateContainerConfigError`. In 833 the generation assertion returned zero and the test stopped before binding. | 1 / 1 |
| `c6a54670` | 303, 305 | Neither UDP probe saw its first response. Neither test reached the port change or backend replacement. | 1 / 1 |
| Stock v1.37.3 | 303, 305 | Both recovered after seven initial unsuccessful attempts. The NodePort reached 8080 then 9090. The ClusterIP reached both servers in turn. | 0 / 0 |

### Bundled retests

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `80c3d9e2` | 832, 833 | Both passed. The Pods went from Pending to Failed with the expected reasons and observed generation 1. Guest traces showed no workload execution. The CPU rejection retained Burstable QoS. | 0 / 0 |
| `80c3d9e2` | 2223, 2229 | Both local directory cases completed with zero exit codes from init and main containers. | 0 / 0 |
| `80c3d9e2` | 2291, 2298, 2303, 2304 | All four tmpfs cases passed, including intentional deletion with a running helper in 2291. All six static volumes across both groups bound and were released and deleted. | 0 / 0 |
| `80c3d9e2` | 1871–1874 | All four emptyDir initialization steps succeeded and the main containers stayed blocked with `CreateContainerConfigError`. No further storage change was needed. | 0 / 0 |
| `35473959` | 902–904 | All three nodes advertised group policy support. Status, logs and exec agreed on 1000, 50000, 60000 for omitted policy and Merge, and 1000, 60000 for Strict. | 0 / 0 |
| `a7741550` | 169 | At 01:29:31 UTC `system:admin` created the request. Approval and issuance followed at 01:29:36. The client created another request as `tester-csr` at 01:29:41. Both requests were deleted. | 0 / 0 |

The initial and final B06 capacity checks both exited 2. The final
sample still found one unrelated guest, 26.176 of 28 CPUs idle, load
2.489 and CPU pressure 1.25. Case 343 did not start and has no rollout
ratio. Neither gate adds a test result. All live fixtures were removed.

### Scope and release decisions

**Pod admission.** A directly assigned Pod can bypass scheduler filters.
In the worker regressions both workloads started before the fixes.
`f29a4b5d` rejects the wrong OS before creating a sandbox.
`c0cbe59b` records the generation evaluated by the scheduler and drops
stale retries. `3bdfab49` rejects CPU demand greater than the entire
node's allocatable CPU. `80c3d9e2` lets the node report that rejection
on forced bindings while retaining checks for competing allocations,
pressure and VM budgets. Ship the CPU changes together. A disconnected
node can temporarily leave the oversized Pod counted against capacity.
The [OS](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_admission.go#L40-L72)
and [CPU](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_admission.go#L39-L140)
checks require terminal reasons. The CPU check also compares the Pod's
generation and QoS before and after rejection.

**Supplemental groups.** Promote 902–904 from H01 into B62 on plain
bundled crun nodes. The [upstream checks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L758-L915)
compare reported credentials, logs and exec. `92a58fcf` stops Strict Pods
from inheriting image memberships. `ab4ea16b` reports initial credentials
from the started OCI process and negotiates support at registration.
Ship the isolation fix with accurate capability reporting. Existing
processes retain their credentials until recreated. Explicit Docker-style
`uid:gid` selection retains the previous behavior under Merge. Mixed VM,
Docker and external CRI nodes do not advertise this capability.

**Client certificates.** [Case 169](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/auth/certificates.go#L61-L189)
requires authentication with the requested key. `3564f75f` captures the
effective requester and protects the spec. `41ca77c0` separates approval
from signing. `35473959` signs a verified, single-CN client request only
during a fresh, versioned approval in enforcing RBAC. The caller also
needs signing and status update permissions. Lifetime is capped at one
hour plus 60 seconds of backdating. Groups, reserved system names,
extensions and past approvals are excluded. `b272713e` restores status
after ordinary webhook mutations. `52932bfb` rejects stale and future
patch versions before admission. `d8be6351` applies status admission to
publication before the combined commit. `a7741550` validates certificate
chains and condition values.

Ship the requester and permission fixes. Check existing signer grants
when upgrading. Treat CA issuance as high risk. Review interaction with
external signers before release. Rolling back cannot revoke certificates
already issued. The focused tests cover delegated approval, denied status
publication, conflicting reviews, key ownership and client CA verification.

**UDP.** In 303 the ClusterIP rule and EndpointSlice selected 8080.
The node had no UDP NodePort listener or rule. In 305 the EndpointSlice
and rule selected the first server. The guests lacked both the conntrack
tool and procfs mapping tables. A separate
workload on `c6a54670` isolated a failure after backend replacement.
The two original source ports received 18 and 10 replies from the first
server, then none from the replacement. A fresh port received 11 replies
and was the only flow counted by the replacement DNAT rule. After 137
seconds idle, all three ports received replies. This suggests stale UDP
translations. It does not explain the initial silence in the catalog run.

Keep both cases open. Verify the original and reply tuples before
removing any mapping. Protect unrelated Services, serving endpoints
and non-UDP traffic. Retain the [UDP NodePort requirements](#unresolved-service-behavior).

On `a7741550`, 294 focused Rust tests passed. The compatibility tools
passed 42 tests. All 2,744 IDs still have exactly one assignment.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `c6a54670` | `5fef042898b3893c4280e6de17e0c892e4ea6905` | `bcad2bb278dd5c4c6b47cfc2ad95ece29647ba4b15d98ca6da3a15ccfe821215` |
| `80c3d9e2` | `7822717629888460258e220e6ee2613db0a2ce79` | `31890d7c8523df5bb064acac345c2ee7966ce025615bb83ca26b0eb2bd67a19e` |
| `35473959` | `b3f67aadfb5cfc0005267df1ede1d91460c1faee` | `aaa92ffabd53f13be40c53f1e670e79ac0eba96a28fdee24538d5ba7aebcad8e` |
| `a7741550` | `7f5a3074e12fbf4b0ce4d17fdc97f1f071bf1e9a` | `967cd7067e6eda98e557b7cca54082fe897d2ce1c1bcb84bfe42026a67293362` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| Stock 169, 832, 833 | `/var/tmp/lk-stock-p0.rGdUh56f/evidence/SHA256SUMS` | `59c1c7337e3ab7213ffeeeb5b786e2cdecf8708dee63ca035d4d005467763fb5` |
| Stock 902–904 | `/var/tmp/lk-stock-groups.axMHNCC6/evidence/SHA256SUMS` | `45226928afb082a6ab5ad078652039e08674d8b96d2e00015ae373f53e235dc2` |
| `c6a54670` B06, 169, 832, 833 | `/var/tmp/lk13a-retry.kAYzGwzH/CONTENTS.sha256` | `1eaa8d3757eb3521eac8f56672f4d9bed8a4dda14ab6df690386f0428ee2a8a4` |
| `c6a54670` 303, 305 | `/var/tmp/lk13a-udp.uB25N7bL/CONTENTS.sha256` | `176f43654b1602d8bbe4a8f4ae4e2e5a96cd0ece5f11d0b7573b9f26318c0fd3` |
| `80c3d9e2` 832, 833 | `/var/tmp/lk13a-80c3d9e2.2JFPnFJ3/CONTENTS.sha256` | `912eea227581a4e45f7a8c8537529bea3ff3aa76f70f4a32b143c2491f3be4cd` |
| Stock 303, 305 | `/var/tmp/lk-stock-udp.0DpYkSL1/evidence/SHA256SUMS` | `7ee3c0d63e2292387ba448cfd5376ca21a26d560c83adea51413e4a42a51bd11` |
| `80c3d9e2` B17 | `/var/tmp/lk13a-b17-80c3d9e2.mJ7QhFOn/CONTENTS.sha256` | `225120600214c22a290d02d683120474583d23ec275ac7eb1897fce8608fd5ca` |
| `c6a54670` UDP | `/var/tmp/lk13a-flow.RTFyNGIL/CONTENTS.sha256` | `2ef5e1189bb03ac30a777314e94790664e989ff59616f6b8088b5f8d922a4e4b` |
| `35473959` 902–904 | `/var/tmp/lk13a-p0.M8Dj1LRk/CONTENTS.sha256` | `1a0c970008cf0d7d762d3cfbc25681f927235ec43df5866a694983a3a6d6d461` |
| `a7741550` 169 | `/var/tmp/lk13a-a7741550.VPMppU2F/CONTENTS.sha256` | `c31bade85c22bbbba2195b63428b98dbb2ec7fe21132cf7360c5a67b326f3592` |
| B06 · 343 | `/var/tmp/lk13a-b06.WFLZPoFg/CONTENTS.sha256` | `a044c9f5dd0de5d3005839055cb19cf143a0cde45ae5b2f8fc71722b004b7179` |

### Sixth checkpoint

**922 distinct cases have passed across litek8s revisions.**
This round added 16 to the historical and campaign union. Of the
174 campaign passes, 113 overlap the 861 credited historical passes.
Set them aside until final verification. The [historical results](../../compat/NONCONFORMANCE.md)
remain unchanged.

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 779 | 394 | 1,173 |
| Extended | 143 | 156 | 299 |
| Planned subtotal | 922 | 550 | 1,472 |
| Review | 0 | 1,272 | 1,272 |

The planned P0 queue has 76 prior failures and 0 prior skips without a
pass. Another 96 P0 cases in review include 18 failures and 78 skips.

Of the 16 new passes, 12 ran on `80c3d9e2`, three on `35473959` and
only 169 on `a7741550`. **2,743 cases remain unverified on that last
build.** The earlier results guide triage only. No skip or exclusion
has been accepted for release.

## 2026-12-29 · UDP backend replacement and node sysctls

This round used exact selections from the v1.37.3 catalog, seed 137003
and one worker. The two exit codes are for the driver and the live
selection checker. Only successful litek8s runs earn credit. The B06
idle gate exited 2 because Fedora was busy. No rollout started for 343.

### UDP flow observations

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `a7741550` | 305, 306, 307 | The ClusterIP, hostNetwork and Local clients received 7, 7 and 11 replies respectively from the first backend and none from its replacement. | 1 / 1 |
| Stock v1.37.3 | 306, 307 | Both clients received replies from both backends. Each logged a transient failure during replacement. Case 306 also logged a failure after ten replies from the replacement. | 0 / 0 |
| `ea638305` | 305, 306, 307 | All three clients reached both backends from port 12345. Each replacement got a new flow ID. | 0 / 0 |

The bundled guests supported read-only conntrack queries through
netfilter netlink. In each failed case the replacement DNAT rule was
present while the original UDP tuple still pointed to the removed
backend. The earlier first-response failure in 305 did not recur.
The [earlier stock run](#baselines-and-controls) already covered 305.

On the new build, kernel records confirmed replies from ready endpoints
in all three cases. Both 307 backends were local to lk2. The client
log filter omitted the DaemonSet names in 307. There were no conntrack
cleanup errors or guest OOM events.

### Node and local volume checks

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| Stock v1.37.3 | 930 | The Pod failed with `SysctlForbidden` at observed generation 1. | 0 / 0 |
| Stock v1.37.3 | 559 | The mount matrix and kubelet lookup succeeded. | 0 / 0 |
| `a7741550` | 559 | All 20 Pod checks passed. The final namespace checks could not start because `pidof kubelet` exited 1. | 1 / 1 |
| `a7741550` | 2105, 2112, 2117, 2118 | The four local `dir-bindmounted` subPath cases passed, including unmount after deletion and read-only paths. | 0 / 0 |
| `a7741550` | 2179, 2186, 2191, 2192 | All four `dir-link` cases passed with verified symlinks. | 0 / 0 |
| `a7741550` | 2142, 2149, 2154, 2155 | All four `dir-link-bindmounted` cases passed with verified links and bind mounts. | 0 / 0 |
| `a7741550` | 2067, 2074, 2079, 2080 | All four `blockfs` cases passed on ext4 loop devices. No test mounts, loop associations, PVs or claims remained. | 0 / 0 |
| `ef019683` | 930 | Pending → Failed with `SysctlForbidden` at observed generation 1. No container started on any guest. | 0 / 0 |

A separate BusyBox Pod with private IPC set `kernel/shm_rmid_forced`
to 1, read back 1 and exited 0. All live fixtures were removed.

After teardown the B06 gate again exited 2. With no other guests or
builds, Fedora had 26.521 of 28 CPUs idle, load 2.133 and ten-second
CPU pressure 1.79. Neither gate counts as a run of 343.

### Independent controls and release assessment

Two controls on `a7741550` exited 0 without changing catalog credit.

- [559](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/mount_propagation.go#L88-L210) uses [a process name lookup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L794-L808).
  With the actual agent's mount namespace, all 20 Pod and five agent
  checks matched. All five mounts and unmounts succeeded. Keep the
  original failure and the existing propagation rules.
- [467](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1240-L1278) requires deletable API server Pods. Restarting the
  embedded server changed its PID from 2143 to 2955. Health returned
  in 0.679 seconds. The original VIP and UIDs stayed stable. A second
  Service got a distinct VIP. Regular and hostNetwork clients received
  240 of 240 expected responses across the checks. Each Service reached
  its own three backends. Keep the upstream skip in review.

[912](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L128-L174)
checks subordinate IDs for kubelet before creating four Pods. The
[runtime](../../src/kube/agent/runtime.rs) rejects `hostUsers=false`.
Installing the lookup tool alone would leave the isolation requirement
unmet. Keep 911 and 912 together in review pending real user namespace
support. Neither case ran here.

**UDP · `ea638305`.** Ship to prevent active clients sending traffic to
removed backends indefinitely. The bundled Linux agent reconciles stale flows
after applying Service rules. It checks both tuples and deletes only by
original tuple and kernel ID. It preserves serving backends across
nodes and during termination. Regression risk is moderate because a
bad match could break a valid flow. Missing kernel support leaves
timeout-based recovery in place. This change does not publish UDP
NodePorts.

**Sysctls · `ef019683`.** The [930 assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/sysctl.go#L162-L181)
requires a terminal rejection. The worker regression previously
reached Running on a fake runtime. Ship the node check to keep
unapproved settings out of new and replacement sandboxes. It checks
the runtime kernel and shared namespaces even under privileged Pod
Security. Existing running sandboxes stay intact. Compatibility risk
is moderate for users relying on unchecked settings. All 159 distinct
focused Rust tests passed.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `a7741550` | `7f5a3074e12fbf4b0ce4d17fdc97f1f071bf1e9a` | `967cd7067e6eda98e557b7cca54082fe897d2ce1c1bcb84bfe42026a67293362` |
| `ea638305` | `82a83fef4a691aff8699d554945129230e0696cc` | `3372142ecd535c4d2ea45f01a9240259e7efefb29141c8e484fc95afadbabdfa` |
| `ef019683` | `5c48b45be109283a9f041cceb97792b3622fdf16` | `2ba0638ec6458888abc9a78e0ce83dc21fb786167f9b97a83139ede8c0904370` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| `a7741550` 305–307, B06 | `/var/tmp/lk13a-a774-udp.Z5W5yRQZ/CONTENTS.sha256` | `aecb9e0fc07405795e6515d758c929d0a2550c7c34c58589c36e38dfa6f68984` |
| Stock 306, 307 | `/var/tmp/lk-stock-udp-local.gncQXvkX/evidence/SHA256SUMS` | `9368c8523481bc4ecd97ee1950d82d0284649ce5c8e5ad2a3fcb7aba5c067bf0` |
| Stock 930, 559 | `/var/tmp/lk-stock-node.eaXemgSN/evidence/SHA256SUMS` | `a85552c623725e706fca2923b08006cc2d15225afe6789ab5d44bf025a9e97c0` |
| `a7741550` 559, 2105, 2112, 2117, 2118 | `/var/tmp/lk13a-b17.lBpPpTwm/CONTENTS.sha256` | `a134d79d606b87798eddc7ffe691459d1cd5c18445882a7e97e21b6bc87b3194` |
| `a7741550` 559, 467 | `/var/tmp/lk13a-controls.bPsM9y19/CONTENTS.sha256` | `f2cb8858f0c43f43ce02408919ca26042d0e1aa7fda6d6051146c21c2f822272` |
| `a7741550` 2067, 2074, 2079, 2080, 2142, 2149, 2154, 2155, 2179, 2186, 2191, 2192 | `/var/tmp/lk13a-b17more.E1177hXV/CONTENTS.sha256` | `8c9ec860eea72f63d56a0b6af1939ca3f23be7dbe1798b81408037c066a14a86` |
| `ea638305` 305–307 | `/var/tmp/lk13a-ea638305.nOENidVD/CONTENTS.sha256` | `0733dc44d42f4e98f58ed9d754812aecc3db1e0ce726569323ff7b4bd8ad5963` |
| `ef019683` 930 | `/var/tmp/lk13a-ef019683.9Cd7b4qq/CONTENTS.sha256` | `232cc74ea0e69fd87c995ea55e5371b073e61e2f9ef1695b3bf76f2dbfc727bd` |
| B06 · 343 | `/var/tmp/lk13a-b06final.PgZbI6m9/CONTENTS.sha256` | `24dcd3c935a7fb1b6875a108184080c9e654ede5384021a9b874420007df5a29` |

### Seventh checkpoint

**942 distinct cases have passed across litek8s revisions.** This round
added 20 previously failing P0 cases. Of 194 campaign passes, 113 overlap
the 861 credited [historical passes](../../compat/NONCONFORMANCE.md).

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 799 | 374 | 1,173 |
| Extended | 143 | 156 | 299 |
| Planned subtotal | 942 | 530 | 1,472 |
| Review | 0 | 1,272 | 1,272 |

The planned P0 queue has 56 previous failures without a pass, 34 bundled
and 22 extended. No planned P0 skips remain without a pass. Review
still has 18 P0 failures and 78 P0 skips.

The 16 storage passes ran on `a7741550`, the three UDP passes on
`ea638305` and only 930 on `ef019683`. **2,743 cases remain unverified
on the last build.** No skips or exclusions have been accepted for release.

## 2026-12-29 · Local volumes, default classes and AppArmor

Each selection used v1.37.3, seed 137003 and one worker. The exit codes
are for the driver and `--check-live`. Stock kubeadm runs are controls.
B06 stopped at the idle check with exit 2 due to CPU pressure and
desktop activity on Fedora. Case 343 did not start.

### Storage comparisons

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `ef019683` | 2618–2620 | All first Pods ran on bound volumes. Bind-mounted directories kept GID 0 instead of 1234. | 1 / 1 |
| `ef019683` | 2604–2606 | The same failure on formatted ext4 loop devices. Neither group reached the second Pod checks. | 1 / 1 |
| `ef019683` | 2618 | Alone on lk2, the source and Pod mount had identical device and inode, mode 0755 and GID 0. | 1 / 1 |
| Stock v1.37.3 | 2618–2620 | Mode 2775. The next user got 4321 after deletion. The single and overlapping users got 1234. | 0 / 0 |
| Stock v1.37.3 | 2604–2606 | The same group transitions on ext4, mode 2777. | 0 / 0 |
| `ef019683` | 2674 | With no default, the PVC stayed at revision 165 through 39 samples after the new default appeared at 166. Timed out at 120 seconds. | 1 / 1 |
| Stock v1.37.3 | 2674 | The PVC acquired `test-default-sc` after about eight seconds. Both serial fixtures restored the original default and set its beta annotation. | 0 / 0 |
| `ef019683` | 1893, 1914 | Both init containers exited 0. The dangling subPath prevented workload startup with `CreateContainerConfigError`. The outside parent directory was not monitored directly. | 0 / 0 |

### Targeted retests and additional controls

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `22b2ee52` | 2674 | The same PVC went from Pending without a class at revision 161 to assigned at 163, immediately after the default appeared at 162. Cleanup restored local-path. | 0 / 0 |
| `ef019683` | 502 | The Ubuntu kernels supported AppArmor. The profile loaded in enforce mode, but only the annotation survived on the Pod. The forbidden write succeeded. | 1 / 1 |
| Stock v1.37.3 | 502 | The annotation and matching Localhost container profile were both present. Enforcement passed. | 0 / 0 |
| `ef019683` | 1349 | The test driver staged and published the unused claim read-write on lk2. The Pod requested neither a mount nor a device. Empty CSI directories remained until teardown. | 1 / 1 |
| Stock v1.37.3 | 1349 | The claim bound and attached. Three samples of the running Pod showed no publication directory, mount or device. The plugin socket remained until guest teardown. | 0 / 0 |
| `b1bcee6d` | 2618–2620 | Bind-mounted directories. | 0 / 0 |
| `b1bcee6d` | 2604–2606 | Formatted loop devices on ext4. | 0 / 0 |
| `b1bcee6d` | 2639–2641 | Plain directories. | 0 / 0 |
| `b1bcee6d` | 2632–2634 | Directory symlinks. | 0 / 0 |
| `b1bcee6d` | 2625–2627 | Bind mounts of directory symlink targets. | 0 / 0 |
| `b1bcee6d` | 2653–2655 | tmpfs. | 0 / 0 |
| `767e238d` | 502 | The annotation became a container Localhost profile. The process profile matched, the forbidden write failed and the allowed write succeeded. No separate denial audit entry appeared. | 0 / 0 |
| `767e238d` | 1349 | Ready on lk3. The volume attached but there were zero stage or publish calls and no mount or device in five samples. | 0 / 0 |

On all six local volume types one Pod got GID 1234, two simultaneous
Pods shared the same inode with GID 1234 and the next Pod after deletion
got 4321. All 18 PV/PVC pairs bound and were removed. Between the second
and third selections the private mirror and LAN hub stopped. The runner
restored both and verified cluster UID, guest hashes and readiness before
continuing. No live test was interrupted.

The 502 comparisons used Ubuntu guests with AppArmor enabled and the
`1d4a5fc9` runner option. The 1349 litek8s fixture used the 48 GiB
CSI profile with the repository default on lk2 and a separate upstream
test driver. The stock comparison only needed the upstream driver.

### CSI mount group verification

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| Stock v1.37.3 | 1124 | The driver advertised the capability. Both requests contained the Pod GID 10284. | 0 / 0 |
| Stock v1.37.3 | 1123 | The driver lacked the capability. Neither request included the Pod GID 2036. | 0 / 0 |
| `b1bcee6d` | 1124 | All nine replies advertised support. All 146 stage and 146 publish requests omitted GID 12132. No mount appeared in 1,829 samples. The Pod timed out at 300 seconds. | 1 / 1 |
| `9b7aa232` | 1124 | All 146 stage and publish pairs carried GID 8840. No mount appeared. The Pod remained Pending for 300 seconds. | 1 / 1 |
| `9b7aa232` | 1123 | Without capability support all 147 pairs omitted GID 8850. No mount appeared. The same timeout occurred. | 1 / 1 |

Both stock Pods reached Running with **no CSI mount** in 635 mount
samples across both tests. Both exited 137 during deletion without
a guest OOM. On litek8s the mock proxy required an empty root-owned
`/var/lib/kubelet/pods` directory on the disposable guests. The original
passive observer decoded the wrong direction for capability fields.
The corrected capture confirmed 97 pairs and the baseline Ginkgo and
JUnit records agreed on all 383 RPCs.
On the retest the observer direction was also corrected. Upstream logs
confirmed every request, and both fixtures cleaned up successfully.

The [upstream assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_mount.go#L53-L82)
waits for Running before inspecting the group. The [mock](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
records the path. Accepting the empty directory as the volume could
send application writes to the wrong storage. Keep the mount requirement
and retest with a driver that exposes a real mount.

### Release assessment for storage and AppArmor

- `22b2ee52` [assigns the new default](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/persistentvolume/pv_controller.go#L965-L1001) to waiting claims. Ship to avoid indefinite waits. A class change scans claims and can start provisioning. Explicit choices including `""`, existing bindings and reservations stay intact.
- `b1bcee6d` applies [first-mount ownership](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/local/local.go#L553-L628) on writable static local filesystems. Ship for non-root access. This has the highest risk because permissions persist and walking a large directory delays startup. Use trusted, dedicated [volume roots](../local-volumes.md). The walk skips descendant symlinks, nested mounts and multiply linked files. Active consumers share the same initialization by device and inode.
- `1d4a5fc9` adds an explicit node distribution to the runner. Select `--node-os-distro=ubuntu` only after checking the guests. The [upstream guard](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/skipper/skipper.go#L203-L209) skips Debian, the default. Ship for reproducibility with low risk. Existing invocations keep their defaults.
- `4b935fb6` [copies valid annotations](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/pod/strategy.go#L973-L1031) into the container profile at creation. Ship because a requested restriction was lost. Moderate risk for conflicting fields, invalid annotations and nodes without the named profile. Changing Pod metadata later does not change confinement.
- `767e238d` [skips unused claims](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/volumemanager/populator/desired_state_of_world_populator.go#L286-L300) before lookup. Ship to avoid unnecessary publication. The main risk is a later consumer. Mount and device requests from init, regular and ephemeral containers still trigger preparation.
- `9b7aa232` sends the Pod group in CSI [stage](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_attacher.go#L366-L384) and [publish](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L251-L262) requests for filesystem drivers advertising `VOLUME_MOUNT_GROUP`. Ship for group access. Incorrect capability advertisements and different groups sharing a stage pose moderate risk. Keep [mount verification](../../src/kube/agent/csi/subpath.rs#L37-L61) and the [documented limits](../kubernetes-integrations.md) for other drivers.

All 423 distinct focused Rust tests passed together on `9b7aa232`.
The 26 Python runner tests also passed. Linux musl passed six focused
storage tests on `b1bcee6d` and all 11 selected tests on `9b7aa232`.
The Unix socket test captured both CSI requests, including
explicit GID zero and omission when the group or capability was absent.

### Independent local ownership control

On `b1bcee6d`, five Pods used one static ext4 PV on lk2 with crun.
UID 20000 with supplementary GID 1234 initially lacked access. With
the writable claim, root and directory modes changed from 0700 to
2770 and a file from 0600 to 0660. The process read and modified it
and created a file owned by 20000:1234. An external symlink target,
a multiply linked file and a nested bind mount retained their original
ownership, modes and data.

A second live Pod requesting 4321 left 1234 in place. A read-only
claim preserved ownership and denied writes. With a matching root,
`OnRootMismatch` left a child at 0:3210 mode 0600. `Always` changed
it to 0:1234 mode 0660. Inventory and teardown passed. This control
adds no catalog credit.

### Storage skip review

The 59 H04 P0 skips were checked against v1.37.3 and the
[in-tree](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L438-L1308) and [CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L152-L175) driver capabilities. Keep all 59
in review. This source check adds no executions, passes or release waivers.

| IDs | Test | Reason |
| --- | --- | --- |
| 1877, 1888, 1899, 1910, 1920, 1931 | [subpath.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L408-L440) | No read-only inline source in the emptyDir or hostPath drivers. |
| 2094–2097, 2131–2134, 2168–2171, 2205–2208, 2242–2245, 2318–2321 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L141-L270) | The suite routes mixed modes to the block pattern and excludes pre-provisioned volumes from the remaining pairs. |
| 2101, 2102, 2138, 2139, 2175, 2176, 2212, 2213, 2249, 2250, 2325, 2326 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L325-L382) | The in-tree local driver lacks clone and snapshot support. |
| 1256, 1258, 1336–1338 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L170-L270) | CSI hostpath is single-node. The two mixed filesystem variants defer to block tests. |
| 1266, 1291 | [provisioning.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/provisioning.go#L480-L492) | Block mode or resizing from a snapshot is excluded. |
| 1272, 1297 | [provisioning.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/provisioning.go#L244-L253) | The driver does not offer ReadOnlyMany. |
| 1344 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L325-L334) | The filesystem pattern leaves SnapshotType empty. |
| 1351, 1354, 1356, 1358, 1376, 1378 | [snapshottable.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/snapshottable.go#L153-L255) | Each snapshot pattern targets the opposite persistent or ephemeral variant. |
| 1360 | [ephemeral.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L186) | The read-only test excludes raw block. |

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `ef019683` | `5c48b45be109283a9f041cceb97792b3622fdf16` | `2ba0638ec6458888abc9a78e0ce83dc21fb786167f9b97a83139ede8c0904370` |
| `22b2ee52` | `4bd687f64b37faecc7362067d27bec19f4540fee` | `7d7aa3ce6ebd2eccf967f7a54a1622191145cf4dd56b9a0feefe82dd1b9fba6e` |
| `b1bcee6d` | `09244017cc00302460767c8623cfa955dfe098d7` | `9a2e05f20548f3ca299f899d390882f51a0fa54bb6fc529be0906f0c9fa5758b` |
| `767e238d` | `c8668078319f49c4f388fdca3a7b588de4ad275b` | `adfffcdfa0656158b2bbecf43a0dd1216c97813b4ede2af60317d236df718396` |
| `9b7aa232` | `e258fe2f05d4b012539f2032a79410aa2236adb6` | `5d04c205a5afc47b8701122f57029250bf810e09acc89d0c93ea9efc854e78fb` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| `ef019683` 2618–2620, 2604–2606, B06 | `/var/tmp/lk13a-r7.1aggZASd/CONTENTS.sha256` | `01e496bc81fc6da042b51ae5f59795292f49d6d0cda755178b1aa229e1d36d68` |
| `ef019683` 2618 | `/var/tmp/lk13a-2618.raY67Fd4/CONTENTS.sha256` | `2f259fee5deefcf58382b8ce9e0fc744d7d6402f7d51c56be35519ac70cd7f97` |
| `ef019683` 2674 | `/var/tmp/lk13a-b55-ef019683.GxA0Jaty/CONTENTS.sha256` | `4f8f393ae045c03ece2c3d36543a6744e6c7afd8fee477aa0a594f5afb5cf1f0` |
| `ef019683` 1893, 1914 | `/var/tmp/lk13a-subpath.WP0i6ZVB/CONTENTS.sha256` | `47857abe1d703360940b45fb50cbf42dab8f7cf0fe998b731b4c9f8a2f428059` |
| `ef019683` 502 | `/var/tmp/lk13a-502.PYi4MgCd/CONTENTS.sha256` | `23c37fc54e07bc8e8b741ee26fbbb77e95a3017bb48ce6bc729bd18321acfee7` |
| `ef019683` 1349 | `/var/tmp/lk-e03.ASDMxu1e/CONTENTS.sha256` | `059c114e3046cce40a01dee41ef778424946e3e9fe8ae0e71f08c54b8b728680` |
| Stock 2618–2620, 2604–2606 | `/var/tmp/lk-stock-fs.jnSw4m11/evidence/SHA256SUMS` | `700c80a060176e0015c48d2b35c8de0d2f899b1bfcc95fd547aa5176874968ec` |
| Stock 2674 | `/var/tmp/lk-stock-sc.837mLapn/evidence/SHA256SUMS` | `402c3b52a123889bac75dbb4eff1fe188c00f3d60b8af410d45195f9c671997b` |
| `22b2ee52` 2674 | `/var/tmp/lk13a-22b2ee52.CMm8zT2T/CONTENTS.sha256` | `f79ed5d3f9697a3516053a2dc3b3efe6e8f6cad0cbc29c3401be78b9d5e645a5` |
| `b1bcee6d` Linux | `/var/tmp/lk-r7-unit.r4MhG2h1/evidence/SHA256SUMS` | `6b70644a05db5f29df9f649cd479d2b92e9751a82ceba1dc1630972fa8421a18` |
| Stock 502, 1349 | `/var/tmp/lk-stock-502-1349.43gfoahd/evidence/SHA256SUMS` | `8e3e5f76e3a66a3d093d946788f519a643494fa2878eb6a18a98e626a473517b` |
| `b1bcee6d` B17, B18 | `/var/tmp/lk13a-b1bcee6d.CVf3YBlv/CONTENTS.sha256` | `909b1798dbc3e877f5fdbc4a120d0eae68853aa02a23c7f46a253d0266c7919f` |
| `767e238d` 502 | `/var/tmp/lk13a-767e238d.dR7LZqjR/CONTENTS.sha256` | `2a362dfc6e182d5e8505f8e6cdc8802d58d3d211a513a4ebd9461d628cbe4a8e` |
| Stock 1124, 1123 | `/var/tmp/lk-stock-e09.tnLZJWgJ/evidence/SHA256SUMS` | `5dc3c886dec5af7149009546ec9c59656f42ef0ba17827ffdf64c29d13138990` |
| `b1bcee6d` 1124 | `/var/tmp/lk13a-e09-b1bcee6d.VO4qzF5K/CONTENTS.sha256` | `70520671dd8994f862030fd6e519b85dc3498e0b5d8cee6bdc78e06bd316714b` |
| `9b7aa232` Linux | `/var/tmp/lk-9b7aa232-unit.Z9p8UEpI/evidence/SHA256SUMS` | `975733812f56188f10fb0a7d616dae7fab2fd6237d8866477c732924021775ab` |
| `767e238d` 1349 | `/var/tmp/lk13a-e03-767e238d.kc5v9Z20/CONTENTS.sha256` | `d8165fa9de99c410af09849982e493ccb55b3190e6487016ace1a345584d22bb` |
| `b1bcee6d` ext4 | `/var/tmp/lk13a-owner-b1bcee6d.UPoA1pzB/CONTENTS.sha256` | `70b4340e4621b8c64f525460e33cca6ea3ebc38fb68389a64c85b83f5d4ff6dd` |
| `9b7aa232` 1124, 1123 | `/var/tmp/lk13a-9b7aa232.SJXxwyzm/CONTENTS.sha256` | `c21cd294c78b39321d859256f9fca7d317c3d09479b72ecdb94bbc90420b9f5b` |

### Eighth checkpoint

**965 distinct cases have passed across litek8s revisions.** This round
added 23 previously failing P0 cases. Of 217 campaign passes, 113 overlap
the 861 credited [historical passes](../../compat/NONCONFORMANCE.md).

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 821 | 352 | 1,173 |
| Extended | 144 | 155 | 299 |
| Planned subtotal | 965 | 507 | 1,472 |
| Review | 0 | 1,272 | 1,272 |

The planned P0 queue has 33 failures without a pass, 12 bundled and 21
extended. No planned P0 skips remain without a pass. Review has 18 P0
failures and 78 P0 skips. No release exclusions have been accepted.

This round verified two new passes on `ef019683`, one on `22b2ee52`,
18 on `b1bcee6d` and two on `767e238d`. These are cumulative results.
Only 1124 and 1123 ran on `9b7aa232`. Both failed, leaving 2,742 cases
unverified on that build.

## 2026-12-29 · CSI publication and DRA claim identity

The Fedora idle gate for 343 exited 2 before starting any guests.
It measured 26.537 idle CPUs against a minimum of 26.6 and CPU pressure
of 1.95% against a limit of 0.1%. No builds or other guests were active.

### Attachment and ownership checks

Each live selection used one ID, v1.37.3, seed 137003 and one worker.
The exits are the driver and `--check-live`. The stock kubeadm runs
are comparisons. On stock, all five workload Pods reached Running
without an actual CSI staging or publication mount in mountinfo.

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| Stock v1.37.3 | 1177 | With `attachRequired=false`, no VolumeAttachment appeared. | 0 / 0 |
| Stock v1.37.3 | 1178 | Without a CSIDriver object, the attachment became attached and was deleted during cleanup. | 0 / 0 |
| Stock v1.37.3 | 1203 | Under File the publish directory and file matched the requested GID 18830. | 0 / 0 |
| Stock v1.37.3 | 1197 | File gave GID 14374. After the switch to None, the next Pod requested 8662 and got GID 0 on disk. | 0 / 0 |
| `9b7aa232` | 1177 | No attachment, as requested. After 150 successful stage and publish pairs the Pod was still Pending at 300 seconds. | 1 / 1 |
| `9b7aa232` | 1178 | The attachment was created, attached, detached and deleted. The same startup timeout followed 149 successful pairs. | 1 / 1 |
| `9b7aa232` | 1203 | On fresh lk1, the driver required a Directory hostPath at `/var/lib/kubelet/pods`. The path was absent. Registration timed out before any claim or publication. | 1 / 1 |
| `4bf52f4f` | 1203 | Manually creating the absent empty directory as root with mode 0750 on all three guests allowed registration and provisioning. The bind mount stayed in the plugin namespace. The Pod requesting GID 4907 timed out at 300 seconds. Guest validation stopped before socket cleanup was confirmed. API drain and teardown succeeded. | 1 / 1 |
| `a0e9e2b0` | 1203 | The node created the directory automatically. Registration and publish succeeded on lk3. The mount stayed in the plugin namespace. The Pod requesting GID 1674 timed out before the ownership assertion. | 1 / 1 |
| `a0e9e2b0` | 1197 | Automatic setup worked again. All 30 samples showed publication only in the plugin. The Pod requesting GID 19376 timed out before the change to None. | 1 / 1 |

Both fresh fixtures verified root ownership and mode 0750 on all three
nodes. Both Pods waited 300 seconds. The underlying directory stayed
at GID 0 and mode 0755. Post-run validation failed in each fixture
because the deregistered mock left `csi.sock` on lk3. API drain and
teardown succeeded. All guest disks and reserved ports were released.

The [attachment test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L46-L109)
waits for Running before looking up the attachment. Publication was
visible inside the driver but no mount reached the node. The
[mock manifest](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-driver.yaml#L86-L107)
omits bidirectional propagation. A successful RPC alone would allow
the Pod to write to an empty host directory instead of the volume.
Keep the mount check. In 1178 the generated attachment name also
differed from the one the test computes. Keep [unique names](../../src/kube/controllers/csi.rs#L480-L485)
to prevent late status patches from updating a replacement attachment.

### Real CSI ownership

For [1203 and 1197](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_policy.go#L48-L185),
the independent control used `hostpath.csi.k8s.io` on lk2, with
distinct writable RWO filesystem claims and no PV fsType. The
driver did not advertise `VOLUME_MOUNT_GROUP`. The guest and Pod
agreed on ownership on real ext4 mounts. The workload requested
GID 1234. The comparison exited 1 before the fix and 0 afterwards.

| Revision | Policy | Root GID / mode | Child directory | File |
| --- | --- | --- | --- | --- |
| `9b7aa232` | File, then None | 0 / 0755 | 0 / 0755 | 0 / 0644 |
| `4bf52f4f` | File | 1234 / 2775 | 1234 / 2755 | 1234 / 0644 |
| `4bf52f4f` | None, then default | 0 / 0755 | 0 / 0755 | 0 / 0644 |
| `4bf52f4f` | OnRootMismatch, fresh | 1234 / 2775 | 1234 / 2755 | 1234 / 0644 |
| `4bf52f4f` | OnRootMismatch, remount | 1234 / 2775 | 1234 / 2755 | 3210 / 0600 |

The deliberately changed file survived remount because the root
already matched. The driver policy was restored and the volumes
were removed. These controls do not count as upstream passes.

On `a0e9e2b0` all three guests created the Pod directory before driver
registration. A process with UID and primary GID 10001, supplemental
group 1234, no capabilities and `NoNewPrivs=1` created a directory
and file with GID 1234 and read its data back under File. With None
on a fresh volume, the root retained GID 0 and mode 0755. Directory
creation and direct writes were both denied.

### DRA preparation and cleanup

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `9b7aa232` | 1011 | The driver advertised both versions. The Pod ran with device-0 over v1beta1. The environment assertion failed. Ordinary cleanup released the device. | 1 / 1 |
| Stock v1.37.3 | 1011 | The same variable came last in the OCI configuration but had another line after it in exec output. Three injected v1 unprepare failures and two replacement Pod warnings preceded successful recovery. | 0 / 0 |
| `4bf52f4f` | 1011 | Both prepare and unprepare succeeded over v1. Direct exec saw the claim marker and the expected variable followed by LF at the very end. The initial assertion still failed before force deletion. | 1 / 1 |

Both baseline failure reports show `user_a=b` last. The
[exec helper](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/pod/exec_util.go#L82-L85)
trims trailing whitespace, then the
[environment assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/utils/builder.go#L552-L590)
requires a newline after the value. The baseline lacked raw bytes.
The retest independently verified the final LF. A two-line Go
reproduction found the required substring in both orders before
trimming, then only when the variable came first. Leave environment
ordering unchanged. Neither litek8s run
reached the [force deletion and replacement](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L512-L588).
Keep protection until cleanup is confirmed. Releasing device
reservations early could expose the device to another consumer.

### Changes and risks

- `b7224815` applies [CSI group policy](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L474-L506) on verified writable Linux filesystem mounts when the driver does not handle the group. The publish context lacked the policy decision in the regression. Ship for non-root access. Moderate risk from persistent permission changes and latency during large recursive walks. Keep [the traversal limits](../kubernetes-integrations.md) and skip delegated and read-only volumes.
- `56b31a0b` prefers the [stable DRA service](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/plugin/dra_plugin.go#L45-L57). The socket regression rejected v1-only registration before the fix. The original dual-version driver used beta, bypassing the v1 fault if reached. Ship for stable drivers. A driver advertising a broken v1 service may now fail. Never replay uncertain requests through another version.
- `4bf52f4f` blocks [a replacement claim](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/manager.go#L350-L368) while the node owes cleanup for an older UID under that name. The restart regression previously reached driver lookup. Ship to avoid overlapping preparations. A stale [journal](../dra.md) can delay reuse until cleanup succeeds. Other namespaces and sharing the same UID remain independent of this check.
- `a0e9e2b0` creates [the CSI Pod directory](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/kubelet.go#L1673-L1691) before registration. On a fresh node 1203 required that directory to start the driver that would create it on first publication. The regression reproduced the missing path. Ship for driver startup. Low to moderate upgrade risk on unsafe paths. The agent checks ownership, permissions and symlinks, preserves existing contents and leaves DRA-only nodes alone. Unsafe paths disable automatic CSI and fail explicit CSI startup.

All 127 selected local tests and 22 Linux tests passed. The sets overlap.
They cover CSI policy and mount rejection, DRA service negotiation,
restart cleanup and the claim conflict warning text.

### H03 restart controls

The [subPath cases](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L340-L366)
and [volume recovery checks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/utils.go#L89-L127)
use [systemctl over SSH](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/pod.go#L108-L147)
to control a standalone kubelet. The separate controls on `9b7aa232`
used the real litek8s agent on lk2 and fresh hostpath CSI claims.
These checks receive no catalog credit.

For 1335, a new PID and heartbeat confirmed restart and the same
container read back identical data. For 1318 and 1317, the API received
a graceful or zero-grace deletion while the agent was stopped. With
zero grace the Pod remained protected until cleanup. After restart
both publication and subPath mounts disappeared. All three checks
exited 0 with no remaining journal obligations or storage objects.

Separate 64 MiB block claims used verified loop devices. In 1255 the
same Pod and container read back all 64 bytes after a new agent
heartbeat and a 20-second wait. Graceful deletion in 1253 and
zero-grace deletion in 1254 while the agent was down left no devices,
pins, mounts or journal entries after recovery. All three exited 0.

For [1238](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_kubelet_restart.go#L47-L105),
the protected PVC stayed terminating and attached to the running Pod
for 61.9 seconds after heartbeat recovery. All 370 samples before Pod
deletion kept the same mount and sentinel inode. One exec failed during
reconnection, then 63 reads matched. The mount disappeared after
Pod deletion. The driver did not log individual calls, so the exact
timing of NodeUnpublishVolume remains unverified.

For [1331–1334](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/disruptive.go#L209-L279),
the replacement Pod requested the same ReadWriteOncePod volume while
the agent was down. Graceful and zero-grace deletion each ran with
unchanged and different requested SELinux levels. Each replacement
recovered its data. No simultaneous consumers or mounts appeared in
1,465 samples. All four lifecycle checks exited 0. SELinux was
inactive in the guests, so label enforcement remains untested.

### Fixture notes

All runs used disposable amd64 KVM guests. The litek8s fixtures used
bundled crun. Setup interruptions before live selection included a
runner checksum mismatch for 1011 and observer preflight for 1203.
Both were corrected on fresh fixtures. The network hub and mirror
were restored before the initial real ownership and filesystem restart
controls. Private network helpers also restarted before the non-root
control. Each fixture was torn down, including the interrupted setups.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `9b7aa232` | `e258fe2f05d4b012539f2032a79410aa2236adb6` | `5d04c205a5afc47b8701122f57029250bf810e09acc89d0c93ea9efc854e78fb` |
| `4bf52f4f` | `2b77a765d24f1741e9a9ff88f471e5cc8aa79f44` | `159ed65d7c03e13a2702e9b805ceb187bc5bb202b144f3e33251c1fbd699b11c` |
| `a0e9e2b0` | `0e4bed9d9a508584d3bc8d5fd51c1a80b2756423` | `f9789c091d78b653e4dd3aca363ebe7738deba90ae0f965dcc9f94ca40d09c40` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r8-b06.cvMJmJDW/CONTENTS.sha256` | `5027e2767fe89f6ad4de20f56bb982ce666e75ed0e4e0d62ad474f7f70b58ce5` |
| E-CSI 9b7aa232 | `/var/tmp/lk13a-fsgroup-csi.YMbYwn5K/CONTENTS.sha256` | `ef7ca0e69700de16ddf788406b1e7e4cf4e1a5b45a1fc2183b1af9d8bb123376` |
| E10 1011 | `/var/tmp/lk13a-dra1011-9b7aa232.Xe1rxLxV/CONTENTS.sha256` | `edfa9422c08004a0dbe6653e2d38494d411577681a530a07185d632a35ccb597` |
| Stock 1177, 1178, 1203, 1197 | `/var/tmp/lk-stock-attach-fsg.IxDBEI28/evidence/SHA256SUMS` | `083c81502e8308d534db3f81002deea4071b7aad8198fbaa8858037a053d11b1` |
| E09 1177, 1178 | `/var/tmp/lk-attach.QCmuCnmY/CONTENTS.sha256` | `821f11525502f4db18b0465374b4aff48bbaaec4ff39d6995012e6139f5ff93f` |
| Linux 4bf52f4f | `/var/tmp/lk-4bf52f4f-unit.jxc9FAlQ/evidence/SHA256SUMS` | `a8d3c9f71d45d3afb7faf5836c8f5641da8f786cd1d301f637e3d30c41c9dba9` |
| Stock 1011 | `/var/tmp/lk-stock-dra1011.NHDwThds/evidence/SHA256SUMS` | `42dc53bb31b2a07d39346bbc580477581147dbea68108c2e32ba3ac3fb19ff97` |
| H03 1335, 1318, 1317 | `/var/tmp/lk-h03.GfGSABfH/CONTENTS.sha256` | `c04e30948cd95b29a65cb0147e9aa9af48b232274778b1f98849fcc650de5542` |
| E09 1203 | `/var/tmp/lk13a-e09-1203.XcWdQC2T/CONTENTS.sha256` | `c49c1a60833249ed2b08197330a62b681b74b2bb353a1941e9b90b7c438daf41` |
| E-CSI 4bf52f4f | `/var/tmp/lk13a-4bf52f4f.Ifl0oqse/CONTENTS.sha256` | `8fb5d758cbbd8cef1e6a3138ac8e2fdccedfd1818253607f2cd10497b17cb3d4` |
| H03 1255, 1253, 1254 | `/var/tmp/lk-block.OTCLoGrq/CONTENTS.sha256` | `c2cb0d34f8258db6429d9523bea9e7ad82aca1bd5001f0b82c57963c72ea6352` |
| E10 1011 4bf52f4f | `/var/tmp/lk13a-1011-4bf52f4f.vleUBzTR/CONTENTS.sha256` | `2d6b5376163787a9cbc478b501766443751f3f8336381f1a780a7dd8535fad7d` |
| H03 1238 | `/var/tmp/lk-1238.sD3WKSRm/CONTENTS.sha256` | `d109a6e13c77f6f4e76ca4442604add55e2f4094472bbc88c538e64b79789145` |
| E09 1203 4bf52f4f | `/var/tmp/lk1203.yHk3O6vv/CONTENTS.sha256` | `26808752b76736eb65d2209c1f8304081c58600ab83231be2be3c31abfbb5358` |
| Linux a0e9e2b0 | `/var/tmp/lk-a0e9e2b0-unit.wGqQtkCp/evidence/SHA256SUMS` | `bbdb94cc1e4472089f64e9a9586d7a8724ccee2f9807966aa610aaf557aaad34` |
| Build a0e9e2b0 | `/var/tmp/lk13a-a0e9e2b0.pu5IfjTz/CONTENTS.sha256` | `4286bf827484b9c831b4328dfb6eea89a037991a88dc791bd62f9f8ce386f070` |
| H03 1331–1334 | `/var/tmp/lk-rwop.JARvpED9/CONTENTS.sha256` | `70282ca00413999c55e29ef5a96c758da99f5ad1e827efcb97b5e4a53b6345dc` |
| E-CSI a0e9e2b0 | `/var/tmp/lk-real-a0e9e2b0.MTvCTgns/CONTENTS.sha256` | `1ef3693c0e40bc6a633b299815f191aa145052f887f1812d9a87803fdb8d8718` |
| E09 1203 a0e9e2b0 | `/var/tmp/lk1203-a0.OEV8UEzl/CONTENTS.sha256` | `2143aade1055321b8d372928dda51713a4d50214384f581627c809408d9dc2b3` |
| E09 1197 a0e9e2b0 | `/var/tmp/lk13a-e09-1197.fiPtFACr/CONTENTS.sha256` | `931cf955439ce2d37423993d5ae9bb390ede30d8a2b1101505dcd3e2385aaee4` |

### Ninth checkpoint

**965 distinct cases have passed across litek8s revisions.** This round
added no upstream passes. Of 217 campaign passes, 113 overlap
the 861 credited [historical passes](../../compat/NONCONFORMANCE.md).

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 821 | 352 | 1,173 |
| Extended | 144 | 155 | 299 |
| Planned subtotal | 965 | 507 | 1,472 |
| Review | 0 | 1,272 | 1,272 |

The planned P0 queue has 33 failures without a pass, 12 bundled and 21
extended. No planned P0 skips remain without a pass. Review has 18 P0
failures and 78 P0 skips. No release exclusions have been accepted.

Five distinct P0 IDs failed on litek8s this round. Stock passed all
five. Only 1203 and 1197 ran on `a0e9e2b0`, leaving 2,742 cases
unverified on that build. The eleven H03 storage controls leave the
original skips open.

## 2026-12-29 · CSI workload credentials and class protection

The first Fedora idle check for 343 exited 2. One other guest used
2.818 CPUs. The host had 24.096 idle CPUs against a minimum of 26.6.
CPU pressure reached 0.52% against the 0.1% limit. No fixture started.
After teardown there were no active guests, builds or tests.
The second check measured 26.608 idle CPUs and 1.97% CPU pressure.
It exited 2. Neither gate counts as a test attempt.

### CSI token delivery

Each v1.37.3 selection used one ID, one worker and seed 137003.
Exits are the driver and `--check-live`. The [upstream test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_service_account_token.go#L37-L103)
waits for Pod startup before [checking publish fields](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L995-L1061).
The key is `csi.storage.k8s.io/serviceAccount.tokens`. The two positive
cases request 600 seconds. The negative case omits the CSIDriver object.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| Stock v1.37.3 | 1217 | Three publishes with the key only in secrets. | 0 / 0 |
| Stock v1.37.3 | 1218 | Three publishes with the key only in volume context. | 0 / 0 |
| Stock v1.37.3 | 1219 | One publish without the key. | 0 / 0 |
| `a0e9e2b0` | 1217 | No key in 149 logged publishes. No independent capture of secrets. | 1 / 1 |
| `a0e9e2b0` | 1218 | No key in 104 logged publish contexts. The mock omitted the secrets map. | 1 / 1 |
| `a0e9e2b0` | 1219 | No key in 148 logged publishes, as expected. | 1 / 1 |
| `8f949a59` | 1217 | Key only in secrets in all 148 logged publishes. | 1 / 1 |
| `8f949a59` | 1218 | Key in all 112 logged publish contexts. Secrets omitted from the logs. | 1 / 1 |
| `8f949a59` | 1219 | No key in 150 logged publish contexts. Secrets omitted from the logs. | 1 / 1 |

All six litek8s attempts registered and attached. Each timed out after
300 seconds at line 86 with the Pod Pending. The driver saw a mount,
but the node saw only a directory. The [mock deployment](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-driver.yaml#L86-L107)
omits bidirectional propagation. Retain the node mount check to keep
workloads from writing into an empty host directory. Revisit these
three failures when a real publication is visible on the node. No
stage log showed the key. The successful calls on Pending Pods are
setup retries and cannot establish periodic renewal.

The fixed 1217 auxiliary check lacked a separate dry-run file. Catalog
selection and JUnit were checked independently. One 1219 setup lacked
a verification script and stopped before selection. A fresh fixture
ran the case once. For 1217 and 1218 residual driver sockets failed
post-run guest checks on both builds. API cleanup and teardown completed.

### Real CSI token rotation

Separate E-CSI controls used `hostpath.csi.k8s.io` on lk2. Each used
a fresh RWO claim, a bound PV, an actual ext4 mount and a successful
file write and read. The dedicated ServiceAccount had no role grants
or automatic token mount. The API retained the test audience, distinct
from the API audience, the 600-second lifetime and the requested delivery
mode. A transparent guest relay checked field presence. The rotation
check compared values in memory. No token values were retained.

| Build | Driver setting | Stage calls | Publishes | Key in secrets | Key in context | Exit |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `a0e9e2b0` | No requests | 1 | 1 | 0 | 0 | 0 |
| `a0e9e2b0` | Secrets | 1 | 1 | 0 | 0 | 1 |
| `a0e9e2b0` | Context | 1 | 1 | 0 | 0 | 1 |
| `8f949a59` | No requests | 1 | 1 | 0 | 0 | 0 |
| `8f949a59` | Secrets | 1 | 2 | 2 | 0 | 0 |
| `8f949a59` | Context | 1 | 1 | 0 | 1 | 0 |

No stage request carried the key. Over 75 seconds the baseline secrets
case never republished. The fixed driver received a changed token after
60.019 seconds with the same Pod, container, mount and file. The policy
and socket were restored. Workload mounts and storage objects were
removed. Empty parent directories remained until guest disposal. The
negative control kept the driver registered without token requests.
These checks establish real delivery and renewal separately from the
three mock tests.

### VolumeAttributesClass protection

The [block and filesystem tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_modify.go#L276-L385)
require protection at creation, through claim modification and while
a retained PV references the class. The [per-test driver](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L291-L306)
uses hostpath 1.17.1 with ControllerModifyVolume, provisioner 6.3.0
and resizer 2.2.0. Both sidecars enabled VolumeAttributesClass.
Each attempt ran separately on the E-CSI fixture.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `a0e9e2b0` | 1276 | Block PV provisioned. Both classes lacked protection. Failed at line 288 before Pod creation. | 1 / 1 |
| `a0e9e2b0` | 1321 | Filesystem PV bound. Same failure at line 288. | 1 / 1 |
| `37fb0b32` | 1276 | Both classes protected on create. Pod used device `7:0` at `/mnt/volume1`. Modification and retention passed. | 0 / 0 |
| `37fb0b32` | 1321 | Both classes protected on create. The Pod mounted the filesystem. Modification and retention passed. | 0 / 0 |

In each retest the PVC moved through InProgress to the requested class.
The class survived PVC deletion and PV retention, then disappeared after
PV deletion. The live checker, strict validation, fixture checks and
teardown all passed. No test volumes, attachments or classes remained.
Inert driver sockets remained until guest disposal. Move 1276 and 1321
from H01 to E37 and E38 respectively. Both exact selections passed
offline validation before and after promotion.

Independent API controls used a Pending PVC and an unbound Retain PV
without a workload. On `a0e9e2b0` both classes were gone after five
seconds with the references still present. On `37fb0b32` the launcher
first failed a permission check. On a fresh fixture both classes stayed
terminating with the finalizer after five seconds. GET returned 404
within 5.5 seconds of removing each reference. Both controls exited 0.

### Shipping assessment

- `05d57188` applies [request validation](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/apis/storage/validation/validation.go#L559-L582) at admission and before issuance. The regression accepted duplicate default audiences. Ship to prevent ambiguous delivery. Low risk for valid drivers. Older invalid settings can now block publication.
- `773631e1` supplies [Pod credentials](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L363-L421) to the selected publish field for persistent and inline filesystems. Three regressions exposed missing tokens and a spoofed attribute reaching stage. Ship for authenticated mounts. Moderate risk because legacy volume context can appear in driver logs. [Limit driver administration](../kubernetes-integrations.md) and prefer secrets. Upgrade both server and agent.
- `8f949a59` renews only existing filesystem publications for drivers requesting republication. Two regressions exposed the ignored flag. Ship to avoid credential expiry on long-running Pods. Moderate risk from driver latency and extra calls. Drivers must handle repeated publishes on the same mount. On failure retain the publication and retry after ten seconds.
- `37fb0b32` protects [all class references](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/vacprotection/vac_protection_controller.go#L428-L453). The create regression lacked the finalizer. Ship to keep the class available through modification and PV retention. Moderate risk from delayed deletion and periodic scans while blocked. Check stale references before removing retained volumes.

All 146 focused Rust tests passed together on the final tree. Linux
passed eight targeted tests on `8f949a59` and ten on `37fb0b32`,
including both class regressions. No full suite ran.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `a0e9e2b0` | `0e4bed9d9a508584d3bc8d5fd51c1a80b2756423` | `f9789c091d78b653e4dd3aca363ebe7738deba90ae0f965dcc9f94ca40d09c40` |
| `8f949a59` | `880d7e67740506de151449fa18f377426f234ae3` | `1d84ce69321cecb76bd0e6ab8e818aaf78f0166ca3f7475e3201ab61756bba44` |
| `37fb0b32` | `6a853776ebc5abb482855b29cbf4348d8476ab1c` | `730e0c23dcbef948ccc91c32bbc867bd34887f8def5e8426a21d690753beb3ab` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r9-b06.jgdm3Cxo/CONTENTS.sha256` | `2d0c5579d6925a4d39a814f2394a66602f5812ecfe507ec3073bae82a6235a1d` |
| Stock 1217–1219 | `/var/tmp/lk-stock-token.JtBLJBKF/CONTENTS.sha256` | `f41b9d90cfc1984263e4c175bcf3d0fcf421d7793e55e8bbdd997a6f7ebfcac2` |
| E06 1217 a0e9e2b0 | `/var/tmp/lk1217.bllzu4By/CONTENTS.sha256` | `2736dd70a5221c976d98f9ba0a87ecd031a3707dc102234af793b40fb00cd98b` |
| E09 1218 a0e9e2b0 | `/var/tmp/lk13a-r9-1218.7rv8ilIb/CONTENTS.sha256` | `c5478534ea3c3b9e1034375f6e64ec221c103e20ce6af93882ad5c038a6635fd` |
| E06 1219 a0e9e2b0 | `/var/tmp/lk-1219.IBdXKTRn/CONTENTS.sha256` | `8a691fb0ba921155cb9c6d5edd2ed22fc7fe700a7b6358d00dc785e9b80b3efb` |
| E-CSI a0e9e2b0 | `/var/tmp/lkidentity.3imdfmR5/CONTENTS.sha256` | `c5e3e42c49d3fbd1b07c0b7a887ed504cefb7ad8a883c8014953fb91f92f5066` |
| Linux 8f949a59 | `/var/tmp/lk-8f949a59-unit.bNYc3T6P/CONTENTS.sha256` | `2fe930663289985a8329a9363ab273cf7c97b7aac7c6e233a543032df16210fc` |
| PGO 8f949a59 | `/var/tmp/lk13a-8f949a59.3McYlaRJ/CONTENTS.sha256` | `700e88e1b9c54ea581c9923bf623911d0d6c8f0a60a933305e1b2c82828d36f9` |
| E06 1217 8f949a59 | `/var/tmp/lk1217-fixed.AD6aC8Ph/CONTENTS.sha256` | `16133fd06b15c461a1dc2dc4769731dbfe61f9487e21c91a8fb28ef577edd687` |
| E09 1218 8f949a59 | `/var/tmp/lk13a-8f949a59-1218.FDgToUV9/CONTENTS.sha256` | `60d7e5231536bb1ff636e626e8fbdf734bd2e0f976c0ab9d8b0779a45e2623d6` |
| E06 1219 8f949a59 | `/var/tmp/lk-1219-8f949a59.lHaazd3Q/CONTENTS.sha256` | `e830e7b09d915bf8017027913f939c82af0807572f3c6bb2b5265e9b5de6068e` |
| E-CSI 8f949a59 | `/var/tmp/lkidentity-8f.wtTu86Td/CONTENTS.sha256` | `83398f3083814a81d0cbb39ca5968baae6a52684c8f66a436d928c928db5e4d8` |
| VAC a0e9e2b0 | `/var/tmp/lk-vac-a0.gbHSIJj3/CONTENTS.sha256` | `72aeb52f296e0b1bde256f5fe267e2d4b73cdd2ee8653e1fc202e7f511e70406` |
| H01 1276 a0e9e2b0 | `/var/tmp/lk-1276-a0.poj5GIoh/CONTENTS.sha256` | `d94cd00b34e9626abad2314a8a3886969b8c97c5f56f7a87a380ef918624f1a1` |
| H01 1321 a0e9e2b0 | `/var/tmp/lk1321.RRFLyae9/CONTENTS.sha256` | `0f13f5448d6d79bfbd7736aadcc20d2c4f2cd8f8e03c84d4706c13adefdecd44` |
| Linux 37fb0b32 | `/var/tmp/lk-37fb0b32-unit.tRLuHhzZ/CONTENTS.sha256` | `07fe162fc3daaaa9f50f8b200d8b2788000a1582fd4d0bce68b8bec825b5a056` |
| PGO 37fb0b32 | `/var/tmp/lk13a-37fb0b32.KsjliXy7/CONTENTS.sha256` | `f75e92182697e2dd7725f4fb0bea2fad9b917de1e1abbac40467a016ec24e2c2` |
| VAC 37fb0b32 | `/var/tmp/lk-vac-37.hz6Q6JMs/CONTENTS.sha256` | `61622c1b739b8039efee8cf1c528a7b6c1543eb74343c4421e1786b8f5227b26` |
| H01 1276 37fb0b32 | `/var/tmp/lk13a-37fb0b32-1276.Rp4k6SoG/CONTENTS.sha256` | `8a6e343c4198184e8de63f51f7f82367e489fa4fc90b87ec425ea84a94aac092` |
| H01 1321 37fb0b32 | `/var/tmp/lk1321-37.VAkgAkht/CONTENTS.sha256` | `f2a60b1138326d16eeb7d8b0d19841b1c21f7a41ecc20199fc1d124776b5d3b4` |
| B06 343 37fb0b32 | `/var/tmp/lk-r9-343.GzhYkXtB/CONTENTS.sha256` | `b7878d645b8c8f283142b5cb633bca4fb1653dafbce6d6c287e5f849164240dd` |

### Tenth checkpoint

**967 distinct cases have passed across litek8s revisions.** The two
new passes are 1276 and 1321. Of 219 campaign passes, 113 overlap
the 861 credited [historical passes](../../compat/NONCONFORMANCE.md).

| Scope | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 821 | 352 | 1,173 |
| Extended | 146 | 155 | 301 |
| Planned subtotal | 967 | 507 | 1,474 |
| Review | 0 | 1,270 | 1,270 |

The planned P0 queue has 33 failures without a pass, 12 bundled and
21 extended. No planned P0 skips remain without a pass. Review has
16 P0 failures and 78 P0 skips. No release exclusions have been accepted.
Only 1276 and 1321 ran upstream on `37fb0b32`. The other 2,742 cases
remain unverified on that build.

## 2026-12-29 · Generic ephemeral volumes and CSI attachment changes

The B06 gate for 343 exited 2 before launch. Two other guests used
1.813 CPUs. Fedora measured 25.177 idle CPUs against the 26.6 minimum
and 0.75% CPU pressure against the 0.1% limit.

### CSI attachment changes

Each [upstream mock selection](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L64-L225)
used one ID, v1.37.3, seed 137003 and one worker. Exits are the driver
and `--check-live`. The reference runs used stock kubeadm. The litek8s
runs used the bundled crun fixture with the upstream driver.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `37fb0b32` | 1176 | Without a CSIDriver, an attachment existed with no attached status, error or FailedAttachVolume event. The computed name returned NotFound at line 199. | 1 / 1 |
| `37fb0b32` | 1181 | Attachment succeeded. The mount appeared only in the driver. Line 134 timed out after 420 seconds waiting for the computed name. | 1 / 1 |
| `37fb0b32` | 1180 | The scheduled consumer rejected the ephemeral source. No claim, PV or attachment appeared. Pod startup timed out at line 88 after 300 seconds. | 1 / 1 |
| Stock v1.37.3 | 1176 | FailedAttachVolume after 120 seconds. The Pod ran when the driver appeared with attachment disabled. | 0 / 0 |
| Stock v1.37.3 | 1181 | The driver changed from true to false. The attachment disappeared about 55 seconds later. | 0 / 0 |
| Stock v1.37.3 | 1180 | The generated PVC had the Pod as controller and bound. The consumer mounted the attached volume. | 0 / 0 |
| `903250ae` | 1180 | The Pod owned the bound PVC. An initial attachment error cleared. Only the driver saw the mount and the consumer timed out at line 88. | 1 / 1 |

All three stock names matched the expected hashes. The first two drains
passed. After 1180 the reference fixture still had a Released PV and
a terminating attachment. Its final drain exited 1. All four litek8s
selections drained API objects but left a mock socket, failing guest
verification. Teardown released the guests and ports in each fixture.
Neither policy change ran upstream on litek8s. Keep the node mount
check so an empty directory cannot stand in for the requested volume.

### Real CSI controls

On both builds the explicit RWO control mounted and read back a written
file. On `37fb0b32`, the same 64 MiB template on a Pod produced no claim
in 45 seconds. Both the positive Pod and the one colliding with a
foreign PVC were scheduled. Neither mounted data.

On `903250ae`, the controller generated the PVC with the correct owner,
label, annotation and size. Deleting the Pod removed its storage. The
collision stayed unscheduled for 45 seconds with FailedScheduling.
Both builds preserved the foreign PVC and PV identities, handle, inode
and sentinel. On the fixed build a setup shell exited 143 during cleanup.
The fixture helpers restarted after ownership checks. Teardown and final
port checks passed. These controls have no upstream case credit.

### Generic ephemeral snapshots

Both [snapshot patterns](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/snapshottable.go#L154-L249)
had 159 unspecified entries in the CI sample. The test waits for the
source Pod to succeed and snapshots its generated PVC. It checks fields,
restore startup and content deletion policy. It deliberately omits byte
comparison. Each fresh E-CSI fixture used a default CSI class, the
v8.2.0 snapshot CRDs and controller, and the upstream test's hostpath
v1.17.1 driver and v8.6.0 snapshotter.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `37fb0b32` | 1357 | Delete. No source claim or mount on lk3. Line 173 timed out after 900 seconds. | 1 / 1 |
| `37fb0b32` | 1359 | Retain. Same failure on lk1. A driver socket persisted until teardown. | 1 / 1 |
| `903250ae` | 1357 | Both Pod-owned claims bound and mounted. Snapshot Ready. Content and class deleted. Two PVCs were terminating in the last sample. | 0 / 0 |
| `903250ae` | 1359 | Restore mounted. Retained content survived until the test set Delete. Two Released PVs remained. | 0 / 0 |
| `903250ae` | 1357 | Repeat with a 240-second drain. The PVCs disappeared after 43 and 50 seconds. Both Released PVs remained. | 0 / 0 |

On the first fixed Delete run setup exited 143 and resumed after an
ownership check, before controller deployment. The repeat drain exited
2 and the overall run exited 1. Only the external provisioner finalizer
remained on both PVs. Do not credit either snapshot case until a clean
drain. Keep the finalizer to protect backend storage.

### CSI stage recovery

Each [stage test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L49-L202)
had 23 passes in the sampled slow jobs. The upstream mock lacks
bidirectional propagation. Both Pods timed out after 300 seconds at
line 179. Each trace included one unpublish and one unstage. API drain
and teardown succeeded.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `903250ae` | 1210 | All 151 stage and publish pairs succeeded. Only the driver saw the mount. A residual socket on lk2 failed guest verification. | 1 / 1 |
| `903250ae` | 1213 | Three InvalidArgument replies followed by 146 successful stage and publish pairs. Node mount missing. Guest verification passed. | 1 / 1 |

### Immediate binding and isolation

The [ephemeral tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L345)
had 44 passes per ID in the sampled CI jobs. Earlier results lacked
proof of backing storage. The three cases below verified four complete
Pod UID, PVC, PV and attachment chains with real ext4 mounts.

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `903250ae` | 1365, 1366, 1369 | Read-only on lk3, read/write on lk2 and two simultaneous Pods with distinct claims, volumes, handles and mount roots. | 0 / 0 |

The two-Pod case checked that a file created on the first mount was
absent on the second. All workload objects and mounts disappeared.
Three socket entries remained before guest disposal. Strict and fixture
checks and teardown passed.

### Fixes and shipping assessment

- `e5158dcf` closes a node read path found while tracing 1180. A test
  obtained a foreign PVC by matching the generated name. Both PVC and
  PV lookup now require the Pod's namespace and controlling UID. All
  41 targeted tests passed after the fix. Ship this independently.
  Risk is low because explicit claim references are unchanged.
- `903250ae` implements the [generic ephemeral claim lifecycle](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/ephemeral/controller.go#L244-L309).
  The controller regression initially failed with a missing claim. The
  controller now copies the template through PVC admission and quota,
  checks the Pod revision on creation and leaves deletion to owner
  garbage collection. Scheduling, binding and publication check ownership.
  The 280 focused tests included quota rejection, collision recovery,
  resync and cleanup. Eight targeted tests passed on Linux. Ship for
  workloads that need temporary provisioned storage. Risk is moderate.
  Pending Pods can now allocate disks on upgrade. Check quota and reclaim
  policies and upgrade the server and agents together.
- `41838ecf` adds coverage for 1176 and 1181. The test exercises both
  a late driver and replacement of a driver that required attachment.
  Publication proceeds without stale metadata when attachment becomes
  optional. An existing attachment stays until the node confirms cleanup.
  Unique names guard against delayed status writes to a replacement.
  All 281 focused tests passed. This test adds no runtime risk and gives
  neither upstream case pass credit.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `37fb0b32` | `6a853776ebc5abb482855b29cbf4348d8476ab1c` | `730e0c23dcbef948ccc91c32bbc867bd34887f8def5e8426a21d690753beb3ab` |
| `903250ae` | `08aafa9977848ed563b530ce945a26a3df20c564` | `8ab23390eef4b00d2cb23c698abf3296db678d5cd606a5c0b43821df94a9f82f` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r10-343.rE2JHy0l/CONTENTS.sha256` | `8ddcf7954513cb50dd4b0ef79b68ea3b64280f6865aa3fd6e6b9337925a54935` |
| Stock 1176, 1181, 1180 | `/var/tmp/lk-stock-r10.bEEBri85/CONTENTS.sha256` | `6fc1a1de12a5d259fead5989a3ba695cbd1f1ce85e9fd0b9b6879a45c7bc5e1d` |
| E09 1176 37fb0b32 | `/var/tmp/lk1176.IUnuGHJh/CONTENTS.sha256` | `575c4e0a7712c4636b6e7736776ffc34c8636ab3dccc3224ca07e7cebd8ae7b1` |
| E09 1181 37fb0b32 | `/var/tmp/lk1181.8xBEUeLv/CONTENTS.sha256` | `4d3413c85ca9c658bc3e1a53b7382593d88f41d048e1fad83ea041ed9369fa66` |
| E09 1180 37fb0b32 | `/var/tmp/lk13a-37fb0b32-1180.TwQAockj/CONTENTS.sha256` | `643874700888c83c39b3dd0233922a485b7779356e39b1763d25cec0f3333d4e` |
| E-CSI 37fb0b32 | `/var/tmp/lkephemeral.FfVZjUVm/CONTENTS.sha256` | `66e8b99be140e086b7417f2fab4560474a648015f3f2fa270698c76213523204` |
| Linux 903250ae | `/var/tmp/lk-903250ae-unit.y7rSQEcs/CONTENTS.sha256` | `c592124abc20a31882474f5608b6fc2ef8ed53abf0f12d04dd1c6b634977256a` |
| PGO 903250ae | `/var/tmp/lk13a-903250ae.uJT9XnEb/CONTENTS.sha256` | `0a46c45484b283aebcc6d9e445aa3ed1041d56fa20589ad6970afe2748f69735` |
| H01 1357 37fb0b32 | `/var/tmp/lk1357.wh2rZDWj/CONTENTS.sha256` | `7ef639980b56689919ab83310a9c77c833fa9ecd643bd07aac842adaa6384489` |
| H01 1359 37fb0b32 | `/var/tmp/lk1359.lENAFdn4/CONTENTS.sha256` | `881862d7ab98f317e88be6f5f7f9453d87f1515c4d595ddd0cab31b44cd0d982` |
| E09 1180 903250ae | `/var/tmp/lk13a-903250ae-1180.sMmGMEli/CONTENTS.sha256` | `288fe1168fadc3b0ee478a79aeb5286f143bdaf0fb8d92b6105dcc6cdd6f80fe` |
| E-CSI 903250ae | `/var/tmp/lk-eph-903250ae.xYxqEk7J/CONTENTS.sha256` | `9e477b1f1a997d31efe2c1f45fcc727de5bdb2308053da2e7e954ef9999bc1c2` |
| H01 1357 903250ae | `/var/tmp/lk1357-fixed.Lq7YwCje/CONTENTS.sha256` | `6b1071686c57d434bb740c72ac0001394ea8dfd4db9146dd562669d0db7c89f8` |
| H01 1359 903250ae | `/var/tmp/lk1359-903250ae.QFVcmigW/CONTENTS.sha256` | `4e87aac0053cd403253ef3580cb76aaa7353264147232a16f69a750504f4a305` |
| E09 1210 903250ae | `/var/tmp/lk13a-903250ae-1210.4nHCd779/CONTENTS.sha256` | `fd6acc31e9c56fd2b0ac592e9d3eb41bde51b5a78842334ffddfe37fd6004518` |
| E09 1213 903250ae | `/var/tmp/lk1213.cehY3uP5/CONTENTS.sha256` | `d820adb261731150ac7c8693fac316e9f44e3aa11c03d453c6d24efbf8bb4168` |
| CSI 1357 drain 903250ae | `/var/tmp/lk1357-drain.fQt26SeZ/CONTENTS.sha256` | `4a6cc4dd385a9f23df4368045a9487e7a10dfeafa9ae765970cd009f6d58f486` |
| CSI 1365,1366,1369 903250ae | `/var/tmp/lk-r11-immediate.jAjUjqgj/CONTENTS.sha256` | `8f3ad6fe1e88706af517cf5320243c541eb07c1e31ef2704e0fc6ed4d7c09559` |

### Eleventh checkpoint

**970 distinct litek8s candidates, 720 exclusions and 1,054 open cases.**
The three new candidates are 1365, 1366 and 1369. Of 222 campaign
passes, 113 overlap the 861 credited [historical passes](../../compat/NONCONFORMANCE.md).
The plan records the original route even for reviewed exclusions.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 821 | 352 | 1,173 |
| Extended | 149 | 155 | 304 |
| Planned subtotal | 970 | 507 | 1,477 |
| Review | 0 | 1,267 | 1,267 |

The [scope review](#regression-candidates-and-scope) leaves 49 P0
failures and 12 P0 skips open. The plan accounts for 12 bundled failures
and 21 extended failures. Review accounts for 16 failures and 12 skips
after 66 scope decisions on skipped P0 cases. No new credit for the
snapshot or mock cases. The separate conformance gate remains unchanged.

## 2026-12-29 · Storage cleanup and Job failures

All selections used unmodified Kubernetes v1.37.3, one worker and seed
137003. The two exits in each row are the driver and `--check-live`.
The Fedora fixtures used three isolated crun guests with 1 CPU and
512 MiB each. The CSI guests used 48+8 GiB disks and a default CSI class.
For both block and delayed filesystem runs a new image download failed
checksum verification. Both used the cached image with the pinned digest.

### Generic ephemeral block devices and delayed binding

The [ephemeral suite](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L345)
had 44 reference passes per ID. All eleven claims below had the exact
Pod controller UID, a bound PV and a matching attachment and mount or
device from the per-test driver. The block tests check device publication
and omit filesystem visibility comparisons.

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `e67c45d9` | 1361, 1363, 1364 | One writable loop device on lk2, two devices in one Pod on lk3 and distinct devices in two Pods on lk1. All five released. | 0 / 0 |
| `e67c45d9` | 1370, 1371, 1373, 1374 | Read-only and writable mounts, two volumes in one Pod and two independent claims on lk2. The second Pod could not see the first Pod's marker. | 0 / 0 |

Workload objects drained without intervention. Three and four socket
pathnames respectively remained inside the disposable guests until
teardown. All owned processes and ports were released.

### Snapshot cleanup after binding

The [original snapshot attempts](#generic-ephemeral-snapshots) left
Released volumes after the driver stopped. Repeated both policies on
fresh E-CSI fixtures with the v8.2.0 CRDs and snapshot controller. The
tests deployed hostpath v1.17.1 and snapshotter v8.6.0. All four claims
had the expected Pod owner and real CSI mounts on lk3.

| Build | ID | Observation | Exits |
| --- | --- | --- | --- |
| `f73e68af` | 1357 | Delete. Ready snapshot and matching restore source. The first drain scan found no remaining test objects or mounts in 1.266 s. | 0 / 0 |
| `f73e68af` | 1359 | Retain. Content survived snapshot deletion until the test set Delete. The first scan found no objects or mounts across 33 mount namespaces in 1.242 s. | 0 / 0 |

Both source and restore PVs, PVCs and attachments disappeared without
forced deletion. Each run left one driver socket pathname inside the
guest until teardown. Neither test compares the restored bytes.

### Filesystem expansion and the block boundary

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `f73e68af` | 1362, 1367, 1372 | The API rejected the resize for 1362 at ephemeral.go:262. Both mounted filesystem cases passed with FileSystemResizeSuccessful and capacity changing from 1 to 1,025 MiB. | 1 / 1 |

1362 reached a running Pod with a 1 MiB block device (7:0). Keep the
filesystem guard. The hostpath v1.17.1 [controller](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.17.1/pkg/hostpath/controllerserver.go#L717-L755)
updates size metadata and the [node](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.17.1/pkg/hostpath/nodeserver.go#L435-L484)
checks the path. A larger reported capacity alone cannot establish
device growth. All six claims, three PVs, three attachments, six
namespaces, mounts and loops cleared. Three driver socket paths
remained until teardown. Only 1367 and 1372 receive credit.

### Job controller baseline

Each [Job case](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go)
had 44 reference passes. B19 ran these four IDs together. All four Jobs
and eight Pods were deleted during cleanup.

| Build | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `903250ae` | 121, 133, 134, 139 | All failed. The built-in controller created two Pods for an external manager. Four indexed Pods lacked counts and failedIndexes was 0-1. Replacement overlapped deletion by 5.34 s. A suspended Job omitted ready for 900 s. | 1 / 1 |

### Regression scope audit

The 298 new decisions preserve every original outcome and record the
requirement for reopening in the [scope ledger](../../compat/nonconformance-scope-v1.37.3.csv).

- 38 cases require a GCE SCSI filesystem SSD. For 34, every one of 22
  selected reports per ID recorded that exact skip. Four also need
  SELinux. The guard exists in both v1.33.13 and v1.37.3.
- 42 in-tree NFS and iSCSI combinations cannot reach the assertion
  under the pinned driver capabilities or test pattern.
- 91 cases require a registry plugin, user namespaces, active SELinux
  or matching volume metrics and conflict detection. The 1331–1334
  controls demonstrated recovery with SELinux inactive. Keep the
  unlabeled negative control 1137 open.
- Nine depend on a named kubelet process, its journal, kube-proxy or
  KUBE-* firewall chains. In 559 the actual agent namespace passed all
  five independent checks, but the upstream process lookup failed.
- 71 need explicit opt-in support. The [pinned defaults](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go)
  and local API and worker paths were checked for atomic volume UID
  overrides, coordinated election, Workload and PodGroup APIs, DRA
  resource accounting, pool status and optional node calls. The
  unset-mode test 1001 remains open.
- 47 require storage operations outside the documented profile. Four
  expand raw devices (1250–1252 and 1362). Another 43 require local
  block devices or formatting. Keep the negative controls 2025, 2026,
  2064 and 2065 open.

### Storage fixes and release assessment

- `e67c45d9` breaks a deletion cycle reproduced with a foreground
  finalizer during the ephemeral audit. After zero grace and CSI release,
  the owning Pod no longer holds its generated claim. Explicit references
  still protect storage. This was a focused reproduction, not an upstream
  hang. Ship to avoid stuck cleanup. Moderate risk if release is premature.
  All 65 targeted checks passed.
- `0f663467` retires a pending CSI reservation once the exact assigned
  Pod UID and claim UID are visible. Other reservations and the external
  provisioner finalizer stay in place. Ship to avoid leaving volumes
  behind after short-lived drivers stop. The extra write and earlier
  reclaim carry moderate risk. All 191 targeted checks passed.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `903250ae` | `08aafa9977848ed563b530ce945a26a3df20c564` | `8ab23390eef4b00d2cb23c698abf3296db678d5cd606a5c0b43821df94a9f82f` |
| `e67c45d9` | `f8ae25f897085c9a90b2ac84554067c53e861318` | `cf5abc06d70611841e626865688f9851b9c1a5e5d6f063a6473d47c46d1c1b5c` |
| `f73e68af` | `e4f5e7ce638701b45936a1340a1e8fcb2d0396fd` | `b3bc4a81b2817c4a2ee674129618ed8dfc3f07583a79af84f1f1358a516b833e` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| B19 121,133,134,139 903250ae | `/var/tmp/lkb19.GHmw54QI/CONTENTS.sha256` | `6398ecb3ed47ea3fd812e5147ad7d60708d1823190b3bc05f9b961463f39db06` |
| PGO e67c45d9 | `/var/tmp/lk13a-e67c45d9.wVzgQ4EP/CONTENTS.sha256` | `fcfc51642b32c2a86bfe80232d65638b3db9367ec497022ae4ea3c86619f593b` |
| CSI 1370,1371,1373,1374 e67c45d9 | `/var/tmp/lk13a-e67c45d9-late.HhsI9fx1/CONTENTS.sha256` | `9368fb7206f8956818ca7980cf978df8a008e3a755c674c3e4fd277a8f8ce8ba` |
| CSI 1361,1363,1364 e67c45d9 | `/var/tmp/lk-r11-block.Q2CSPxUS/CONTENTS.sha256` | `60d8d1221ce6cc3f1db701ec9b3015a741e4c407c42138f2f28e77f76ae34b8c` |
| PGO f73e68af | `/var/tmp/lk13a-f73e68af.p05JmxAh/CONTENTS.sha256` | `eb82c4dfc1474d4db8e5505d15327fb6ba203b92abe28eb21f387c72f1f0479b` |
| CSI 1357 drain f73e68af | `/var/tmp/lk1357-f73.hDiN4C52/CONTENTS.sha256` | `9bf86e41ba463d35fcc6b9eccf6fa4bf30ad5cf2941d848177effdbbb3dae99b` |
| CSI 1359 drain f73e68af | `/var/tmp/lk1359-f73.HBZCGUJK/CONTENTS.sha256` | `672974fe506390b1cf47c7b711fdd09b87def5740ecd3e736ae1a6b0c2ed6c4c` |
| CSI 1362,1367,1372 f73e68af | `/var/tmp/lk-expand.Gemm03hT/CONTENTS.sha256` | `f2eb734180b76ea0cd89f654f8b4167da9c2d9c9b3c1be8fa958e76acbf2e44f` |

### Twelfth checkpoint

**981 distinct litek8s candidates, 1,018 exclusions and 745 open cases.**
The new candidates are 1357, 1359, 1361, 1363–1364, 1367 and 1370–1374.
Of 233 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md).

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 821 | 352 | 1,173 |
| Extended | 160 | 155 | 315 |
| Planned subtotal | 981 | 507 | 1,488 |
| Review | 0 | 1,256 | 1,256 |

The [scope review](#regression-candidates-and-scope) leaves 28 P0 failures
and seven P0 skips open. Seven failures use bundled fixtures, 20 use
extended fixtures and one remains in review with the seven skips.

## 2026-12-29 · Controller fixes and resize rollback

Bundled Fedora runs used three fresh crun guests with 1 CPU, 512 MiB
and two 8 GiB disks each. The two exit codes are the driver and
`--check-live` for v1.37.3 with one worker and seed 137003. All runs
released their objects, processes and 11 fixture ports.

### Job retests

After the [four failures](#job-controller-baseline), observe the exact
[Job assertions](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go)
and Pod UIDs during reconciliation.

| Revision | IDs | Evidence | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 121, 134, 139 | External manager retained, no status or Pods. Active/failed/terminating went from 0/0/1 to 1/1/0 with replacement after 5.51 s. Ready went from 0 through 1 and 2 back to 0. | 0 / 0 |
| `d715b365` | 133 | Both indexes carried counts 0 then 1. Four Pods exited 1. The final failedIndexes value was `0,1`. | 0 / 0 |

134 passed the [Job state assertions](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go#L500-L550).
The deletion event still showed Running for the original Pod. The watch
did not establish a terminal Failed phase on the Pod itself.

### ReplicationController default deletion

The [garbage collector test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/garbage_collector.go#L446-L485)
also appeared in v1.33.13 and had 44 reference passes. Inspection of
the binary confirmed a UID precondition and no propagation policy.
The [core/v1 strategy](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/replicationcontroller/strategy.go#L58-L72)
defaults to orphaning. Watches tracked the same two Pod UIDs per attempt.

| Revision | ID | Evidence | Exits |
| --- | --- | --- | --- |
| `f73e68af` | 40 | Both Pods retained the reference and disappeared within 5 ms of controller deletion. Zero remained at 30 s. | 1 / 1 |
| `bc156823` | 40 | Both references cleared. Both original Pods survived to the 30 s check without replacement or adoption. | 0 / 0 |

### Container restart controls

The [resize suite](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_resize.go#L85-L255)
already had restart scenarios in v1.33.13. Each case had 24 exact CI
passes. Check the original cgroup v2, OOM score, restart and status
assertions and verify readiness after reversal.

| Revision | IDs | Evidence | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 751, 767, 780, 784 | CPU 20→25→20m or memory 35→40→35 MiB. Each application restarted twice. The init container restarted twice in 780 and zero times in 784. | 0 / 0 |

All temporary extended resources drained. These are container grants.
Pod-level resource changes require a separate admission and cgroup path.

### Release assessment

- `4783fa24` hands off custom managedBy Jobs and validates the immutable
  manager. Ship to prevent duplicate work. Existing users of a custom
  value must have their controller running. All 60 focused tests passed.
- `28cb697e` writes ready zero on suspension. Ship for accurate status.
  Low risk. All 21 Job tests passed.
- `f73e68af` adds per-index failure counts, including zero on the first
  Pod. `d715b365` encodes adjacent pairs separately as in the
  [upstream formatter](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/job/indexed_job_utils.go#L165-L179).
  Ship for correct retry metadata and interoperability. Low risk to
  clients comparing strings. Counts still depend on retained history.
  The focused runs passed 61 and 48 tests.
- `d5453c87` holds the slot during deletion under Failed replacement.
  `18245ff7` records pending failed UIDs before releasing the tracking
  finalizer, then folds them into the aggregate. Ship to avoid overlap
  and skipped retry limits. Moderate risk from extra writes and delayed
  deletion if status updates fail. Zero grace can leave no exit code.
  The focused runs passed 67 and 66 tests.
- `bc156823` uses the orphan finalizer for named core/v1
  ReplicationController deletes without an explicit choice. Ship to
  prevent Pod loss. Moderate risk for clients relying on cascading
  deletion by default. Request Background or Foreground explicitly.
  All 30 focused checks passed.

### Storage and optional features

The [in-tree drivers](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L102-L386)
already included iSCSI and NFS in v1.33.13. The pinned version registers
NFS v3 separately. The 61 iSCSI cases had unspecified results throughout
the CI sample. Each NFS case passed 22–44 times. The 149 exclusions
need [unsupported native storage](../kubernetes-integrations.md#unsupported-volume-sources)
or binding, including unused claims and static negative controls.
`f34bfdcc` enables isolated selection of 2328 and 2391. These check
[dynamic rejection](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L260-L295)
before binding. Require evidence of rejection beyond Pending.

The other 18 decisions require optional node, controller, API or storage
features. All 159 reports were unspecified per case. Keep plaintext
gRPC 854, health disabled 1112 and default node operations 1001 separate.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `f73e68af` | `e4f5e7ce638701b45936a1340a1e8fcb2d0396fd` | `b3bc4a81b2817c4a2ee674129618ed8dfc3f07583a79af84f1f1358a516b833e` |
| `18245ff7` | `884a2c6388026dde9157af2c99e87d986edb4098` | `af640f39c686b90c71699ab0af40fa3fa6f3ecd9e8a0ac510ca3f63ba4e95731` |
| `d715b365` | `3563ee87c98c0fef6e30e7543afd4d585be2dbef` | `385de64942c91454b19cc3ba5184fa3584f422f5310a2dbe1be4bca952425a90` |
| `bc156823` | `b1c2a56f33c83878f76dd1f33f19e97c10a55d8a` | `65c1299283d3abe280b579ef0bba2141987470490cc0a4eeea0955960f0d0d3f` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| B18 40 f73e68af | `/var/tmp/lk40.HtxMLCVS/CONTENTS.sha256` | `c0688a14dbbbf8d674fde9de99a93d18d66f638900e660d0be9da53359deb62e` |
| PGO 18245ff7 | `/var/tmp/lk13a-18245ff7.IvNNqeoK/CONTENTS.sha256` | `19554207d8a3d9a65e40a339010ece68c92d093c966d09e2b3c8d8c7645caa56` |
| B19 121,134,139 18245ff7 | `/var/tmp/lk-b19.hUdgzqlI/CONTENTS.sha256` | `cec56c7eeef10b7b7d755f81613c28600f8b687ee8d9a6dcb0a70a30c4d2e3f0` |
| PGO d715b365 | `/var/tmp/lk13a-d715b365.wzPVrsqn/CONTENTS.sha256` | `9b65846bd318e10ef956529aaf14e42f40084e560a9cec27674e008349a12270` |
| B19 133 d715b365 | `/var/tmp/lk-b19-133.FlpOWqh5/CONTENTS.sha256` | `445f8a974e24b461a96a85e915a3e2b0327c61ab5e4c2fffd8774cae5f04abcc` |
| Resize 751,767,780,784 18245ff7 | `/var/tmp/lk-resize.XidRBIkV/CONTENTS.sha256` | `7264e8f09d7dd8f0722ba3e8baa6d6e6dabd8fd159d643914e8dc065137155e5` |
| PGO bc156823 | `/var/tmp/lk13a-bc156823.RIPf5l87/CONTENTS.sha256` | `4ba67f853a7f9af3c5c22fd174eb0edd410ae2bc0fc8aebd9926b2185d29d2f1` |
| B18 40 bc156823 | `/var/tmp/lk40-bc156823.LPQy8Pp1/CONTENTS.sha256` | `1bf93b379ef016ec3c61eaa7058725f62a6f6e490918fa0122dd3f381ed25bfc` |

### Thirteenth checkpoint

**990 distinct litek8s candidates, 1,185 exclusions and 569 open cases.**
The nine new passes are 40, 121, 133, 134, 139, 751, 767, 780 and 784.
Of 242 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). The review of the
original 1,777 cases accounts for 23 new passes and 1,185 exclusions.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 830 | 343 | 1,173 |
| Extended | 160 | 155 | 315 |
| Planned subtotal | 990 | 498 | 1,488 |
| Review | 0 | 1,256 | 1,256 |

## 2026-12-29 · Container grants, health probes and mock mounts

Three fresh Fedora crun guests per run used 1 CPU, 512 MiB and two
8 GiB disks each. Exits are the v1.37.3 driver and exact live checker,
one worker and seed 137003. All runs released their processes and 11 ports.

### Container resize and reversal

Container resize was beta in v1.33.13. The newer [Pod budget suite](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_level_resources_resize.go)
also includes cases that leave Pod requests and limits absent. The
first selection below had 24 reference passes per case, the second 23.
Every application restarted once per change and recovered readiness.
Both selections passed CPU, memory, OOM score and cleanup checks.

| Revision | IDs | Evidence | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 748, 749, 750, 752, 753, 754, 755, 756, 757, 758, 761, 762, 766, 768, 781, 782, 783, 785, 786, 787, 788, 789, 790, 794, 795 | Three init containers restarted twice. Eight others retained their identities. | 0 / 0 |
| `d715b365` | 576, 577, 578, 579, 586, 587, 588, 589, 596, 597, 598, 606, 607, 609, 636, 637, 638, 639, 640, 641, 649, 650, 651, 652, 653, 663, 664, 668, 677 | Four init containers restarted twice, ten stayed unchanged. Checked 129 container generations. | 0 / 0 |

The 69 cases changing Pod budgets require parent cgroup enforcement
and safe grants. The resize strategy explicitly rejects these changes.
Keep creation control 702 and deferred ordering 717 independent.

### gRPC liveness

The [TLS probes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/container_probe.go#L580-L630)
extend the plaintext checks present in v1.33.13. All 159 CI entries
per case were unspecified. Both targets served TLS on port 5000.

| Revision | IDs | Evidence | Exits |
| --- | --- | --- | --- |
| `d715b365` | 854, 856 | 23 TCP connects per case, no payload or restarts. Both timed out. | 1 / 1 |
| `9a5ae91b` | 854, 856 | Plaintext failed at 14.98 s. TLS Check succeeded at 15.01 s, then failed at 25.12 s after the 20 s transition. One restart each. | 0 / 0 |

The TLS sequence uses timing and lifecycle observations. The encrypted
response was not decoded. The baseline observer raised an exception at
shutdown after both deletions. Independent cleanup checks passed.

### Mount and rejection evidence

[1177](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L74-L105)
had 44 reference passes. Both attempts used the [extended fixture](#deployed-mock-csi-mounts).
The consumer, node and driver shared the publication root, device and
inode. Both initial guest checks detected a dead plugin socket.

| Revision | IDs | Evidence | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 1177 | First attempt. No attachments in 168 lists. API drained but the socket remained. | 0 / 0 |
| `18245ff7` | 1177 | Second attempt. No attachments in 175 lists. Final checks on all three guests passed after guarded socket cleanup. | 0 / 0 |
| `18245ff7` | 2328, 2391 | Ready NFS v3 and v4.0 provisioners, Pending for 300 s each. No explicit Block rejection. | 0 / 0 |

Credit only the second 1177 attempt. Both NFS cases remain open. The
selector used `f34bfdcc`. Only the stable provisioner annotation was
present and the binary contained only the beta key. Check for a
claim-specific rejection after `79514f40`.

### Scope decisions

The [DRA profile](../dra.md) lacks the capabilities required by 27
cases, each with ten CI passes. v1.33.13 already exercised taints,
prioritized requests and beta APIs. Extended resource translation and
consumable capacity arrived in 1.34 and custom health messages in 1.36.
Keep plugin precedence, invalid resource names and simple v1beta1 claims
separate. The other 19 exclusions concern embedded CSI consumers. Both
versions create a directory in the mock RPC without a real mount.
The deployed driver overlay cannot help those consumers.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `18245ff7` | `884a2c6388026dde9157af2c99e87d986edb4098` | `af640f39c686b90c71699ab0af40fa3fa6f3ecd9e8a0ac510ca3f63ba4e95731` |
| `d715b365` | `3563ee87c98c0fef6e30e7543afd4d585be2dbef` | `385de64942c91454b19cc3ba5184fa3584f422f5310a2dbe1be4bca952425a90` |
| `9a5ae91b` | `9dd5331a5f590eea2870498ea8e69852e12f1d0d` | `57e2248d828d07263465f1956485afcb9cb02983479be87627f0784bf84d3ab3` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 25 · 18245ff7 | `/var/tmp/lk-resize25.WPTcHoqF/CONTENTS.sha256` | `c1c079ee06f76ab5024126b44964903ecbe38e35f4cd4c2260200cee1fae02f9` |
| 29 · d715b365 | `/var/tmp/lk-resize-29.TbT1kFPe/CONTENTS.sha256` | `54a1d05967f4ad4384c17155bc1e23d50638a8403a234b29d36742ae083c998a` |
| 854,856 d715b365 | `/var/tmp/lk-probe-854-856.kWD9MzLh/CONTENTS.sha256` | `e5456e6ad28b296db9bf1e195cbc244a68e837d2ee88c67839f4f988fac26e80` |
| PGO 9a5ae91b | `/var/tmp/lk13a-9a5ae91b.zBkrCQEX/CONTENTS.sha256` | `936fe70a666228c9f09e965ba078b32af997b02b5143fa86ae1c54288e2b88ad` |
| 854,856 9a5ae91b | `/var/tmp/lkprobe-9a5ae91b.j1LEDDqe/CONTENTS.sha256` | `da6f0cf01e8d47d518047ab8d071d379d4720f5ca0374d149acaca6b7e8bd707` |
| 1177 MAP 1 | `/var/tmp/lk-map.tcQWUWsg/CONTENTS.sha256` | `b1010a99a108917e39792dc364d1b60901502af9c1d09b295b2dd0a8fd21b7c9` |
| 1177 MAP 2 | `/var/tmp/lk-1177.TGYs6sWp/CONTENTS.sha256` | `e391136462defec36dd9e1cec091a34ac87b188795c61bdaca2ccb1cc46980ae` |
| 2328,2391 18245ff7 + f34bfdcc | `/var/tmp/lknfs.Y72UWy80/CONTENTS.sha256` | `784408fb48caf05e26f9fe79a00d37188a44c8f3bf49148f8ee77969cf35bc62` |

### Fourteenth checkpoint

**1,047 distinct litek8s candidates, 1,300 exclusions and 397 open cases.**
Of 299 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original 1,777
cases, 80 have new passes and 1,300 have scope decisions.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 886 | 289 | 1,175 |
| Extended | 161 | 154 | 315 |
| Planned subtotal | 1,047 | 443 | 1,490 |
| Review | 0 | 1,254 | 1,254 |

## 2026-12-29 · Admission diagnostics and driver-backed checks

The following v1.37.3 selections used fresh Fedora x86-64 crun guests
(three nodes, one CPU, 512 MiB and two 8 GiB disks each), seed 137003
and one worker. Exit pairs refer to the driver and exact live checker.
The teardown checks are separate.

### Admission and DRA

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `8dff3155` | 983 | ResourceClaim and template each returned 422 before namespace authorization and 201 after it. | 0 / 0 |
| `8dff3155` | 989 | One Ready monitor on lk3 and zero misscheduled. The generated admin claim received device-0 and the correct Pod reservation. | 0 / 0 |
| `ad7a0a3a` | 80, 81, 443 | All four policies observed generation 1. The valid NodePort 30000 remained after rejected writes. | 0 / 0 |

Both pins include the [admin label check](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3734-L3776)
and [monitor](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L591-L633).
They had 54 and ten upstream CI passes respectively. The 983 loop
depended on the exact denial diagnostic fixed in `ed370ebf`. Its driver
disables kubelet integration. Case 989 used DRA v1, CDI and successful
prepare and unprepare. It did not prove concurrent device sharing or
inspect the process environment. Both fixtures drained automatically.

For [80 and 81](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/validatingadmissionpolicy.go#L142-L309)
the correct policies had empty type checking. The invalid CRD policy
reported an integer/string mismatch and undefined maxRetries. The
built-in policy reported both type mismatches at the expected fields.
Both cases had 44 upstream CI passes. [443](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1664-L1692)
checked range diagnostics on create and update after `32104332`.
The report retained the assertion results without raw rejection bodies.
The CRD, policies, Service, EndpointSlice and namespaces drained.

### Snapshot cleanup and Pod identity

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 1223, 1224 | Both passed on attempt eight of CreateSnapshot. The first API drain exited 2 with one snapshot class from 1224. | 0 / 0 |
| `18245ff7` | 1224 | Reproduced the leftover class. Guarded fixture teardown restored the baseline. | 0 / 0 |
| `18245ff7` | 1241, 1242 | Inline on lk3 and PVC on lk2 reached Ready. Two dead sockets required guarded cleanup. | 0 / 0 |

E27 adds the three snapshot APIs and snapshot controller v8.2.0.
Both [snapshot tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L103-L285)
exist in v1.33.13. All 159 sampled reports per case were unspecified.
The first case retained the terminating PVC's source protection for
about 128 seconds and protected snapshot content during deletion.
The second does not retain its class for framework cleanup. Independently
check the deletion Secret references and that the Secret has data,
without recording its values. Credit the clean rerun for 1224.
After the namespace and driver are gone, compare against the baseline.
Require exactly the observed class UID, unchanged resourceVersion,
driver and namespace attribution, no references, finalizers or deletion
timestamp. Delete once with both UID and resourceVersion preconditions
and verify the original inventory. Stop on any difference.

For [Pod information](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_workload.go#L73-L159)
both versions use a deployed driver. The extended mount fixture
proved node-visible mounts and matching Pod name, namespace, UID,
service account and ephemeral flag on publish. Both unpublish paths
matched. Initial fixture validation exited 1. Use the guarded procedure
from 1177 for each deregistered driver. All three unchanged guest checks
and teardown then exited 0. These are extended fixture passes only.

### Pending live validation

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `d715b365` | 717 | On lk1 Pod 4 got 666m and Pod 2 stayed at 62m despite priority 1000. The API and cgroups agreed. The serial assertion timed out at 312.57 s. | 1 / 1 |

The [ordering test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_resize.go#L821-L1042)
was absent from v1.33.13 and had 22 CI passes. The API drained, with four
cgroups still in the last sample before guest teardown. `bb0d916c`
reserves space for feasible earlier retries by priority, Guaranteed QoS
and deferred time. The local reproduction failed before the fix and
12 focused tests passed afterward. Require live grant order 2, 3, 4, 5.

Other changes awaiting their upstream checks include hostname override
admission and runtime (`3bdbe02a`, `46120bc2`), environment limit
fallback (`c313ba16`) and default IngressClass (`9e743b71`).
The quota cases 57, 58 and 64 had 53 upstream passes each. `37085b43`
handles cross-namespace affinity. `aaebf496` accounts for referenced
volume classes and `0ef1140f` seeds the confirmed class at binding.
The external resizer owns later changes. All 51 focused checks passed.
For 92, `7ea47caf` drops missing Job references and reports MissingJob.

The loop controls in `cf4f48d2` require bound Filesystem claims.
In 2064, `65b7947d` rejects volumeDevices before preparing storage.
The old unit reproduction returned a prepared path. All 22 volume tests
passed afterward. Require the specific mismatch and prove no preparation
for the unused volume in 2065. Local Block claims remain unsupported.

### Scope decisions

The [scope ledger](../../compat/nonconformance-scope-v1.37.3.csv)
retains the exact requirements, source locations and conditions for
reopening each case. Both upstream versions include these families.

- `855adcac` separates 13 native NFS consumer cases and seven stale
  subPath tests needing both the kubelet bind layout and real CRI
  discovery. The PV timestamp and dynamic rejection controls stay open.
- `0df14721` separates 23 cases including mutable DNS installations,
  provider cleanup, scheduler and node handlers, density benchmarks,
  user namespaces, NFS disruption and node or zone routing. The seven
  routing tests each had 44 explicit CI skips. Their missing endpoint
  selection logic matters even on labeled nodes.
- An interrupted local subPath selection produced no usable results for
  2068–2071, 2106–2109, 2143–2146, 2180–2183, 2217, 2219, 2220 and
  2292–2295. The guests and ports were released. Keep all 23 open.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `8dff3155` | `4c18cdea3f9b6400150b51913d831c728476c807` | `d3787b8396745b1b0b6bce0a84642c0f23cca4f5d783c2d472300da12474e582` |
| `ad7a0a3a` | `3106aac7e8243531c8a186449f2d3b1c393cccb3` | `5fd1737cb183bd319fc9619b48dc01bbe9976a04c2e6603d7af5e22c65faacbb` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| E27 1223,1224 18245ff7 | `/var/tmp/lkE27.SbK2L9Qn/CONTENTS.sha256` | `653b57bf71b481039fc36d92e54c76696617d5f12d24b62435e293242a2a6914` |
| E27 1224 18245ff7 | `/var/tmp/lk1224.6rugSqMm/CONTENTS.sha256` | `7690268b16c9c51dc879fc9d73c346aa909cc3c2b84cf91a86f5ebbd62f6e132` |
| PGO 8dff3155 | `/var/tmp/lk13a-8dff3155.GDoT5iKE/CONTENTS.sha256` | `821a76d9eaaedabd3d78e9a0faa44fc4da0ecc08d7cd5db1eadab257edcaa112` |
| 983 8dff3155 | `/var/tmp/lk983.lyfK75ut/CONTENTS.sha256` | `266700178da950b7f0ccd0219c4e0bb3e41a395b580e39b2f73aafa363ad50a2` |
| 989 8dff3155 | `/var/tmp/lk989.6c2sbLaC/CONTENTS.sha256` | `d54acc10fe7c487ac95504765e5540f44021a2b2f1e3b765952e359dc0105e21` |
| 717 d715b365 | `/var/tmp/lk-717.a15R1avk/CONTENTS.sha256` | `f48b4d182be2f7ae0a0dc4fd1be705378f30f55c963799a1ec3497aaa580cbca` |
| 1241,1242 18245ff7 | `/var/tmp/lk-workload.iYC7ZH7B/CONTENTS.sha256` | `e47c14b2c27cb828532e1fc19f4e745b737dbe1845d680460b467f97a27ba21b` |
| PGO ad7a0a3a | `/var/tmp/lk13a-ad7a0a3a.YDtmR5En/CONTENTS.sha256` | `bb0c196cdf4a7c4aa0273d8c746d332b9af4b7cf77b57c9e1aa7376e9b69016c` |
| 80,81,443 ad7a0a3a | `/var/tmp/lkvap-ad7a0a3a.Gck7MAbk/CONTENTS.sha256` | `dcbaf5647efa69e823d2d0038b4e22d6d99df523c6c06464aa8ff8f41d2f5c76` |

### Fifteenth checkpoint

**1,056 distinct litek8s candidates, 1,343 exclusions and 345 open cases.**
Of 308 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original 1,777
cases, 89 have new passes and 1,343 have scope decisions.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 890 | 293 | 1,183 |
| Extended | 166 | 150 | 316 |
| Planned subtotal | 1,056 | 443 | 1,499 |
| Review | 0 | 1,245 | 1,245 |

## 2026-12-29 · Local storage and node lifecycle

These v1.37.3 selections used one worker, seed 137003 and fresh private
Fedora guests. The default was three crun nodes with one CPU, 512 MiB
and two 8 GiB disks each. Exit pairs show the runner and live checker.
Fixture cleanup is recorded separately.

### Local volumes and NFS controls

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `d715b365` | 2073, 2075, 2076, 2077, 2078, 2111, 2113, 2114, 2115, 2116, 2148, 2150, 2151, 2152, 2153, 2185, 2187, 2188, 2189, 2190, 2222, 2225, 2226, 2227, 2297, 2299, 2300, 2301, 2302 | 29 static bindings and distinct consumers. All 35 reads matched, including six paired mounts. | 0 / 0 |
| `d715b365` | 2085, 2123, 2160, 2197, 2234, 2309 | Writable setup succeeded. Each read-only mount rejected the write with exit 1 and left the file absent. | 0 / 0 |
| `ad7a0a3a` | 2328, 2391 | NFS v3 and v4.0 provisioners explicitly rejected Block after 4.002 and 5.978 seconds. | 0 / 0 |

The [subPath cases](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L193-L338)
also appear in v1.33.13. Each had 23 or 44 passes in the CI sample.
The backings were a directory, a directory symlink, bind mounts of
both, tmpfs and ext4 on a loop device. The read-only checks required
an actual read-only filesystem error. Guest checks found no remaining
test paths, loops or mounts.

Both [Block controls](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L112-L144)
had 23 CI passes each. E46 requires a Ready external provisioner and
a ProvisioningFailed event for the exact PVC UID. Both claims carried
matching stable and beta annotations and stayed Pending without PVs.
A five-minute timeout alone had previously masked the missing signal.
The fixture uses an emptyDir export and exercises no NFS client I/O.

### CSI policy and Pod information

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 1197, 1203 | File changed root GIDs from 0 to 3504 and 17159. None left GID 0 despite a request for 10394. | 0 / 0 |
| `18245ff7` | 1239, 1240, 1243, 1244 | Six consumers saw the expected context across both PodInfoOnMount transitions, absent CSIDriver and explicit false. | 0 / 0 |

Both pins include these tests. Each had 44 upstream CI passes.
Use the temporary mount propagation setup from 1177. All nine consumers
ran with matching node-visible mount roots and UID-correlated publish
and unpublish calls. In 1197 the original file kept GID 3504. Only the
upstream assertion observed the short-lived file under None.

The API drained, but guest verification initially exited 1 with two
and four dead sockets respectively. Apply the 1177 teardown checks to
each recorded socket after deregistration. The guarded removals,
final checks on all three guests and teardown exited 0.

### Node and Ingress results

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `ad7a0a3a` | 554, 556, 557, 835, 838, 883, 884 | Five passed. Both sleep hooks removed the container on time but left Running in the API. | 1 / 1 |
| `9e743b71` | 322, 324, 533, 534, 569, 571–575 | All ten passed. Two invalid hostname requests returned 422. | 0 / 0 |

The [sleep hooks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/lifecycle_hook.go#L594-L688)
also appear in v1.33.13 and each had 53 CI passes. Removal took 30.095
and 50.105 seconds. Neither held Pod reported finishedAt. Credit only
554 for host aliases, 835 for graceful removal, 838 for eviction at
10 MiB against a 5 MiB limit and 883–884 for sidecar readiness during
termination. API and runtime cleanup passed.

Both hostname commands agreed. The resource values were 2 CPUs and
67108864 or 446910464 bytes, the latter from node allocatable memory.
Ingress selected the sole default or ingressclass1 on equal timestamps.
The unequal-timestamp branch remains unverified.

### Driver shutdown and admission baseline

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `8dff3155` | 1012, 1013, 1015–1017, 1019, 1022, 1040 | Interrupted after two ResourceSlice cleanup timeouts. No live JUnit. | 1 / 1 |
| `8dff3155` | 1036 | Containerd passed the environment assertion, then retained one node-owned slice for 120 seconds. | 1 / 1 |
| `bc156823` | 80, 81 | Earlier baseline stopped after 1203.81 seconds in 80. The runner never reached 81. | 1 / 1 |

In the first run, 1040 released its reservation and 1012 removed its
generated claim. Both unprepared devices but left three slices each.
1017 showed a pass marker and three unprepares. 1015 stopped during
setup. No credit for any of the eight. Both DRA API drains failed.
The guests, plugin sockets, CDI files and ports were released. The
containerd control preserved the expected final line without changing
the command or environment.

The baseline for 80 sampled the policy 236 times after the CRD was
established, without observing status. Cleanup succeeded. Retain the
previously recorded passes on `ad7a0a3a`.

### Changes awaiting live verification

- `e3a07ad8` isolates 2577 from the native NFS client tests.
  `760eff0c` timestamps PV phase changes. `4a743628` fills missing
  Pod budgets after container admission for 810. `5e2f6cf3` uses
  those requests for whole-Pod HPA utilization in 208. A local 250m
  sample against 500m at 20% recommended three replicas.
- `ca7fd609` and `6cb37045` withdraw headless EndpointSlices and
  release proxy ownership when a Service switches providers (455–456).
- `f1521083` validates fileKeyRef for 545–546 and `e40bffe7` reads
  quoted assignments from a prepared node-visible emptyDir on each
  start. Limit the file to 1 MiB. The tests in
  [file_key.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/file_key.go)
  postdate v1.33.13. The sample has 159 unspecified entries per case.
- `e0179b0e` applies individual restart policies and exit code rules
  for 120, 711, 712 and 714. `536394b5` reports observed exits before
  removal for 556–557. `5c49a10b` adds two fixed kubelet metric routes
  for 292 and 295. `4419e2cf` counts confirmed exits for 512.
- `7511b13f` exports nominal APF seats and `c18e4f5e` updates
  FlowSchema Dangling conditions for 8. For 27, a local kubectl 1.36.1
  probe only failed with stale discovery. Retry first with an empty
  cache and the pinned client.
- `0879b74a` respects explicit nil claim names in 971 and 1026.
  `4e9e9efb` allows the [30-second restart interval](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/manager.go#L63-L75)
  before deleting unchanged slices controlled by the reporting node.
  A session change cancels pending cleanup. `4cdf2821` supplies the
  standard CRI Pod UID selector needed to locate the workload in 1306.
  E47 still needs a real CSI bind mount and successful remount.

### Scope decisions

The [ledger](../../compat/nonconformance-scope-v1.37.3.csv) retains the
original outcomes, cited sources and conditions for reopening.

- `2901eff3` separates 12 UDP publication checks. TCP case 448 stays open.
- `ea73e3ef` separates two unsupported local Block bindings and 16
  disruption cases lacking the required initial UID-addressable mounts.
- `5b3caf5e` separates StorageVersion identity collection (79), specific
  post-start hooks (86), unverified external metrics adapters (190, 223),
  deprecated ComponentStatus (243) and native histogram exposition (298).
  The upstream adapter disables certificate verification. Retain verified
  transport for the autoscaler identity.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `9e743b71` | `23d59334d769032a142abf91ae59c5dfb397b441` | `d05825f4e17ad83295aa443c8c831b9f842200ea31821aedb095a1dfb91c38b7` |
| `6cb37045` | `493b044fb5a3cb9b5b4b8c7225cfcf27bac2fc67` | `ec793e0967572bd243251c02a2a2d137bca201a4637e666e76b08192effcc923` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 80,81 bc156823 | `/var/tmp/lkvap.sBXKo3lE/CONTENTS.sha256` | `29beaba50a29f9a6bb57212eb20893457c1aa0a16bd6a9be97399aba9ea36627` |
| Local subPath (+) d715b365 | `/var/tmp/lksub.CJBwHH2C/CONTENTS.sha256` | `a2f5fab5f327e1f68704979fd0d03fdb5ed8499c68204866139ca9082091485e` |
| Local subPath RO d715b365 | `/var/tmp/lk-readonly.jscHJIOs/CONTENTS.sha256` | `32884ed27018142f3b93974ea140d258f562938e7358acd3c970688a863aad2a` |
| PGO 9e743b71 | `/var/tmp/lk13a-9e743b71.OWF5ExT5/CONTENTS.sha256` | `5658edf96781cc51c200b97691acdaef974b802b37e3899301fe1000aaad314f` |
| 2328,2391 ad7a0a3a | `/var/tmp/lknfs-ad7a0a3a.PwFYiqSQ/CONTENTS.sha256` | `fcb79267ecc029b19898c157226f99d84734a2c21a17b8b608a23cbcf7ee37ed` |
| MAP 1197,1203 18245ff7 | `/var/tmp/lk-fspolicy.yGCyTXXP/CONTENTS.sha256` | `65fdf6de863847a4f47c5a2f8017e1a8464455a5c92126ca6da385b6afead2f1` |
| 1016,1015,1019,1017,1012,1013,1040,1022 8dff3155 | `/var/tmp/lk-claims.CmetIVGd/CONTENTS.sha256` | `e65f557fdf9acb0b6b91e7e468e52bc4b1f88741e50e2b7cc13121d0678a4b6b` |
| 554,835,838,556,557,883,884 ad7a0a3a | `/var/tmp/lknode-ad7a0a3a.6AJJ8tiA/CONTENTS.sha256` | `93870c8fd40f657a6b5060daf1bb9cb3cba6bbe1aead53ddebdf6102e587d7b0` |
| PGO 6cb37045 | `/var/tmp/lk13a-6cb37045.mQgN8AVn/CONTENTS.sha256` | `7d348169839fb9529687f1907f76c86e7c6b73ede031815839a325230a525ff3` |
| CRI 1036 8dff3155 | `/var/tmp/lk1036.cgz7cPbZ/CONTENTS.sha256` | `60139a1a0423f6173ac88d54f62e0439784c7be2155f1e06e10cd3eac17231c5` |
| 569,571,572,573,574,575,533,534,322,324 9e743b71 | `/var/tmp/lkhost-9e743b71.bpUdG9sY/CONTENTS.sha256` | `714860c4c3f8aa108d299ca35ce4b9e6de24d1aa60c606f6a36fbce21132d222` |
| MAP 1239,1240,1243,1244 18245ff7 | `/var/tmp/lk-context.FHIOtsof/CONTENTS.sha256` | `21c63ed46242dfee890b80489323ba35d913cb64835ec3ca81f2cee159f8e634` |

### Sixteenth checkpoint

**1,114 distinct litek8s candidates, 1,379 exclusions and 251 open cases.**
Of 366 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 147 have new passes and 1,379 have scope decisions.
These are results across revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 940 | 255 | 1,195 |
| Extended | 174 | 145 | 319 |
| Planned subtotal | 1,114 | 400 | 1,514 |
| Review | 0 | 1,230 | 1,230 |

## 2026-12-29 · CSI publication and resize order

These focused v1.37.3 runs used isolated Fedora guests, one worker and
seed 137003. Exit pairs refer to the runner and live checker. A failed
selection stays failed even when individual assertions completed.

### Published CSI volumes

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `18245ff7` | 1198, 1199, 1200, 1201, 1202, 1204, 1205 | Seven fsGroup policies and transitions passed across 12 consumers. | 0 / 0 |
| `18245ff7` | 1210, 1214 | Stage, publish, Running, unpublish and unstage. The reused volume completed that sequence twice. | 0 / 0 |
| `18245ff7` | 1217, 1218, 1219, 1220 | The token key appeared only in secrets, only in context, then in neither for both controls. | 0 / 0 |
| `18245ff7` | 1178, 1179, 1180 | All three Pods ran. The calculated attachment name returned 404 in 25 observations between reads of the actual attached object. | 1 / 1 |

All four selections used the temporary propagation overlay and verified
mount roots and publication RPCs by Pod UID. Observers confirmed all 12
directory GIDs and 11 file GIDs. Only the upstream assertion covered the
second file in 1200. In 1214 the first unstage finished at 22:23:57.103 UTC
and the second stage began at 22:23:59.036. Token evidence retained only
key placement. The API drained, but initial fixture checks failed on
7, 2, 4 and 3 stale sockets respectively. Guarded removal and unchanged
guest checks passed before teardown.

The [stock lookup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/volume/fixtures.go#L222-L235)
hashes the handle, driver and node. Both pins use it for a missing
CSIDriver, explicit attachment and a generic ephemeral claim. Each had
44 upstream CI passes. The generated claim in 1180 had the correct
controller UID. Keep unique attachment names to fence late status
patches. `7d2eb199` and `e54c6853` exclude these three and the two
earlier policy transitions 1176 and 1181. None receives pass credit.

### Local controls and deferred resize

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `6cb37045` | 2064, 2065 | Both Filesystem claims bound. The first Pod remained Pending with the exact volumeDevices mismatch. The second ran without using the claim. | 0 / 0 |
| `6cb37045` | 2577 | The NFS server exported /exports. The unclaimed PV was Available with a transition time. No client mount was requested. | 0 / 0 |
| `6cb37045` | 717 | Requests arrived in order 4, 3, 2, 5. The API and cgroups confirmed grants in order 2, 3, 4, 5. | 0 / 0 |
| `6cb37045` | 27 | Cold discovery started without cached files. The custom field description passed the upstream explain check and the test CRD disappeared. | 0 / 0 |
| `6cb37045` | 57, 58, 64, 92, 455, 456, 810 | All seven passed, including quota release, MissingJob, proxy withdrawal and Pod resource defaults. | 0 / 0 |
| `d715b365` | 2081, 2082, 2119, 2120, 2156, 2157, 2193, 2194, 2230, 2231, 2305, 2306 | Host sessions exited 143. The private network hub disappeared during 2231. The runner skipped 2230. | 1 / 1 |

The [mode mismatch](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L299-L353)
allows the event wait to expire. Both event APIs showed only Scheduled.
Credit 2065 alone from that pair. `d71c92c7` reports the local mismatch
as FailedMount in both directions. Require a live warning for 2064.
The loops and backing files were removed. The [resize ordering test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_resize.go#L821-L1042)
verified `bb0d916c` with a priority-1000 Pod, a Guaranteed Pod and two
Burstable Pods. All test cgroups disappeared.

The older pin contains 27, the three quota cases, 92 and both proxy
cases. The sample had 159 unspecified results for 27, 53 passes each for
the quota and CronJob tests and 44 each for the proxy checks. Quota usage
for cross-namespace affinity went from zero to two and back. The proxy
stopped routing headless slices and restored service after the provider
label was removed. Case 810 preserved 50m and 50Mi across an update.

Ten completed restart cases each had two restarts, the same Pod UID
and inode, and 62–63 seconds of stable recovery. The interrupted selection
failed strict verification. Its remaining resources disappeared only
with guest destruction. Hold these ten for an individual JUnit check
and retry only the unfinished directory pair.

### Scope and setup decisions

- The secondary ServiceCIDR in 433 was stored but never reconciled.
  A diagnostic Ready condition still left its VIP outside the accepted
  range. In 439 the test sends traffic to an unassigned externalIP.
  The bundled proxy has no policy for accepting such destinations.
- `f3bd6346` preserves the observed failure in 448. The bundled bridge
  gives Pod clients access to a serving, terminating backend through the
  peer NodePort. The independent external client was refused there.
  S11 requires peer Pod access with ready backends. Reopen on a change
  to that routing policy and repeat both client paths.
- Case 831 needs terminated Pod GC set to exactly 100. The earlier run
  retained 1,000. In 1533 the provisioner role and the in-tree NFS
  binding and reclaim path are both missing. Rejecting Block claims
  in 2328 and 2391 cannot establish successful filesystem binding.
- The health-disabled and unlabeled controls 1112 and 1137 both wait
  for Running. Their hooks select the embedded mock that creates a
  directory without a mount. Keep the mount check. For 1112 verify an
  actual NodeGetVolumeStats call when a suitable fixture is available.
- `54d14993` permits exact selection of six local readback and three
  default CSI recovery tests. Keep the fixtures separate. Each needs
  real worker service control, a new PID and a fresh heartbeat.

### Changes awaiting live verification

- `7195e92e` serves measured API health on /metrics/slis. `2d40f0bb`,
  `e249d13f` and `de77d998` expose filesystem statistics, block capacity
  and verified CSI publication counts. Check Linux device sizes and
  counts after restart. Inodes refer to the backing filesystem.
- `a27a859c` preserves local PVC conditions and `202639bf` tracks Unused.
  `878abd8b`, `e765e42d` and `a9cc9fe7` filter, score and retry delayed
  claims using CSI capacity. `b313fd42` counts distinct attached or
  requested handles and `79e60181` retries when an attachment disappears.
  Verify actual placement and contention before counting these cases.
- `59712c8e`, `044e2b73` and `e6028cdb` address the [retained PV case](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L595-L745).
  Local tests reproduced a premature 6Gi report instead of 1Gi, a
  Released phase after clearing claimRef and an obsolete size marker.
  Require a fresh NodeExpandVolume call before accepting the larger size.
  `f9c3c6c1` allows explicit static local Block prebinding while refusing
  unsupported use before path access.
- `d7ceb17a` reports missing DRA preparation and `5ae348ce` rejects
  invalid container resource keys. `a98e1d90` supports direct v4 WebSocket
  port forwarding and `afbc1b5a` preserves persistent stdin across detach.
  Verify the actual bytes and process lifetime on Linux.
- `aff32ff2` restarts Pod containers in place on a matching exit. Verify
  init ordering, sibling restarts, condition clearing and loop prevention
  together on workers with the new generation labels.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4cdf2821` | `affd6dd2d2fe596fd69e2ea5539b02384d1e247d` | `75ca8368510e4f55a282ca569871b58e2d3e37824fec84fe733b63a7cff807a0` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| MAP 1198,1199,1200,1201,1202,1204,1205 18245ff7 | `/var/tmp/lk-fsgroup7.tTOPe6wL/CONTENTS.sha256` | `0c09938e7bf933eb3032a7ce0a1b1e971ca01a5e7b69126144bf72dc4391172c` |
| Local subPath restart d715b365 | `/var/tmp/lkrestart.eSRXWm1V/CONTENTS.sha256` | `026c5d526c5b92de9281feb207e23b33a3c6455c34cf3601411d348fb70efa53` |
| MAP 1210,1214 18245ff7 | `/var/tmp/lk-stage.vofbYHsJ/CONTENTS.sha256` | `083c51c3a7a483bb634062c222deeacc467ce9f6248ee89fc7288348f8631c38` |
| MAP 1217,1218,1219,1220 18245ff7 | `/var/tmp/lk-service.HTDsshoB/CONTENTS.sha256` | `b96f5864cd03cae2379236b1d9b42fb2f718874755f8a4f185d7dbc67eab62a5` |
| PGO 4cdf2821 | `/var/tmp/lk13a-4cdf2821.qrXkabD5/CONTENTS.sha256` | `082c4fe77381231a1593f1b286fae9e741023b83e19ad574e83c89d31241a612` |
| MAP 1178,1179,1180 18245ff7 | `/var/tmp/lk-attach3.TJxu9WAd/CONTENTS.sha256` | `d697ff00d7ba9e90f09ac958c39dddaef3d4f5ac2973edce55e7a3f6451786ce` |
| 2064,2065 6cb37045 | `/var/tmp/lk-loop.0MfJxm0q/CONTENTS.sha256` | `17d6f5a8d5437b156ba94718d3b8dcad8e67a4bd98e4d0542e01e89a42c124e4` |
| 717 6cb37045 | `/var/tmp/lk717-retest.JMiWxsAf/CONTENTS.sha256` | `73b90f13957b0c2722ccbc13eead667006ae02126ab004754966980e2d154be0` |
| 57,58,64,92,455,456,810 6cb37045 | `/var/tmp/lkquota.EfLhkgtv/CONTENTS.sha256` | `04c853366d150a15384e55cf9c47fb6b54c519d5e938c94723ff2408cedf0db8` |
| 2577 6cb37045 | `/var/tmp/lk-nfs2577.a4COYtSR/CONTENTS.sha256` | `e91379b4ca405d80acd48f9ae881221dbf7f5475891be9a773352a9d9c680cde` |
| 27 6cb37045 | `/var/tmp/lk-crd27.up4f9C0i/CONTENTS.sha256` | `c41ae0f5acb81c58f557bce8637e586c299f03f7eee168e1faf2880a3fde59fa` |

### Seventeenth checkpoint

**1,138 distinct litek8s candidates, 1,391 exclusions and 215 open cases.**
Of 390 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 171 have new passes and 1,391 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 951 | 249 | 1,200 |
| Extended | 187 | 157 | 344 |
| Planned subtotal | 1,138 | 406 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-29 · Device cleanup and scheduled workloads

All selections used v1.37.3 with seed 137003, one worker and three
isolated Fedora guests. Exit pairs show the runner and live checker.
The API classification case checked custom objects upstream. Independent
response headers were captured only for the baseline classes.

### Service and workload checks

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `4cdf2821` | 8, 292, 295, 556, 557 | Classification and both kubelet metrics paths passed. Both Pods exited 0 with the finalizer present, one at the shortened deadline and one after its 50-second hook. | 0 / 0 |
| `4cdf2821` | 120, 711, 712, 714 | The Job succeeded on the same Pod's second attempt. Container Always, Never and the matching exit 42 rule produced one, zero and one restarts respectively. | 0 / 0 |
| `6cb37045` | 436, 437, 452, 453 | The terminating endpoint still served. The second Service survived changes to its peers. NodePort and ClusterIP switched backends after one and four idle intervals of about 130 seconds. | 0 / 0 |

Allow more than 300 seconds for cleanup in 436. The 240-second check
exited 2 within the Pod's grace period. The follow-up exited 0 after
natural deletion. No affinity or termination settings changed.

### Device claims and cleanup

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `6cb37045` | 971, 1026 | The scheduler advanced Pod versions 187 to 188 and 235 to 236 before UpdateStatus. Both requests conflicted. One node-owned slice also remained in 1026. | 1 / 1 |
| `4e9e9efb` | 1012, 1017, 1040 | The generated claim was deleted, nine CDI entries mapped to the expected containers and the named reservation cleared. Five claims completed prepare and unprepare. All seven slices disappeared. | 0 / 0 |
| `4e9e9efb` | 1011, 1036 | On containerd both reached the environment assertion and passed it. The slice from 1036 disappeared 33.814 seconds after socket removal. The old Pod in 1011 remained readable. | 1 / 1 |

The entire containerd attempt remains failed. Keep 1036 separate from
the bundled runtime and verify its individual cleanup before credit.

### Force deletion and device ownership

The [force-delete test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L510-L588)
requires a kubelet at least as new as 1.34. It passed on stock
v1.37.3. On litek8s, the first GET after deletion failed the NotFound
assertion. Twelve injected v1 unprepare failures left the old Pod,
claim reservation, CDI file, journal entry and terminating namespace
until guest destruction. Both slices drained. Replacement never ran.

`59d81f67` preserves 1011 as a failed capability gap. The
[device cleanup contract](../dra.md) keeps the reservation until
acknowledgment. Reopen once ownership can survive deletion of the
API objects and a node restart. Verify both UIDs, blocked replacement
and eventual recovery.

### Fixes pending upstream verification

- `b265703f` and `60bb4af4` address 49 and 47. The Go client
  round-tripped 24 of 24 built-in groups with observability enabled.
  Aggregated OpenAPI v3 now fetches available schemas on demand
  with a five-second timeout and 8 MiB limit. Check a live extension.
- `fd39c88b` reports selector evaluation failures for 987 and 1021.
  `0b6b72db` admits preassigned Pods with direct claims in 1018 while
  retaining node authorization. They can stay Pending and consume
  quota. `a0437e15` reports missing templates through an Event so the
  [status update in 971 and 1026](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L1594-L1611)
  can use the original Pod version. The regression reproduced the
  change from 68 to 69 before the fix.
- `517f4132` rejects invalid CronJob zones in 94. Both pins check
  rejection only. The controller now honors valid named zones.
  Test the clock changes separately and keep the embedded IANA
  data current. Previously ignored zones can change launch times.
- `b1ef1725` checks numeric CSI attachment error 8 on the current
  binding after the 123-second mount wait in 2562. Only opted-in
  drivers can trigger rejection. `de069611` honors the administrator's
  PV reservation in 1290 across different class names. The two pins
  explicitly supply both classes. Check that deleting the second
  consumer leaves the first mount usable.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| PGO 4e9e9efb | `/var/tmp/lk13a-4e9e9efb.34RLbiEw/CONTENTS.sha256` | `224939aa8a546d1921aebc5082b6e87a12efb4103ac487a53985420863a856ba` |
| 971,1026 6cb37045 | `/var/tmp/lknil.Df0ptDWs/CONTENTS.sha256` | `76295f8bca4f71b14a698e9fb5584ed254ef29ec5dac84b3464917982da9095b` |
| 436,437,452,453 6cb37045 | `/var/tmp/lk-affinity.Ic93v6CI/CONTENTS.sha256` | `f42a49d6ce85f6389d22fb782ef262fcb3b6bb379197264e38ff2bf89336c21d` |
| 8,292,295,556,557 4cdf2821 | `/var/tmp/lk-five.ZhEklU9Z/CONTENTS.sha256` | `9e39d94ff1baab9ededb842fda441df9b7c51420bbf30b0c3fb408853a6f1385` |
| 120,711,712,714 4cdf2821 | `/var/tmp/lk-restart.wHxAoquZ/CONTENTS.sha256` | `366855f2d45571f8dec396fc925a9c622e163b5279e9c7a8f248d08e3e42b453` |
| 1011,1036 4e9e9efb | `/var/tmp/lkforce.bep7R7CX/CONTENTS.sha256` | `ff2e5dbd2c75fe16215801021fbff64f0ada4406db52a66e182a465ecf268cfe` |
| 1012,1017,1040 4e9e9efb | `/var/tmp/lk-edra.7ybAFhV9/CONTENTS.sha256` | `c73eb270c0b0ba2d4d46a56a9bdb79824043971dfbc2c1c06de4c4a9555da66a` |

### Eighteenth checkpoint

**1,154 distinct litek8s candidates, 1,392 exclusions and 198 open cases.**
Of 406 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 187 have new passes and 1,392 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 964 | 236 | 1,200 |
| Extended | 190 | 154 | 344 |
| Planned subtotal | 1,154 | 390 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-29 · Pod limits, environment files and storage recovery

The live runs used the v1.37.3 binary, seed 137003 and one worker on
three disposable guests. Exit pairs show the driver and live checker.
A mixed result retains its original exit codes.

### Workloads and storage

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `4cdf2821` | 537–543, 545–548 | All eleven EnvFiles checks passed. Both hooks ran. The missing key blocked startup in 543, both invalid Pods returned 422 and optional keys were omitted. | 0 / 0 |
| `4cdf2821` | 702, 809, 814, 822, 824, 827 | All six Pods reached Ready with the right QoS. Only the requests-only control 822 passed. The other five lacked child or parent limits. All cgroups drained. | 1 / 1 |
| `18245ff7` | 1188–1190, 1196, 1237 | All five consumers retained their IDs and mounts without restarts. Three expanded from 1 to 6 GiB. In 1196 allocation reached 4 GiB before capacity. The unlimited control made no expansion calls. | 0 / 0 |
| `4cdf2821` | 2562 | The attacher returned integer code 8 with a ten-second driver update period. The unattached record omitted attached. The Pod stayed Pending for four minutes without mounting. | 1 / 1 |
| `4cdf2821` | 2241 | Both workers passed SSH and restart preflight. The provider gate skipped the test before Pod creation. | 0 / 1 |

The EnvFiles observer captured six direct hashes. Init commands, exit
status and runtime output covered the remaining instances. The two 422
response bodies were unavailable. The CSI group exited 1 on the first
fixture check. Five dead sockets passed the identity guard and were
removed. The unchanged final checks, API drain and teardown exited 0.

### Inline claims on containerd

A read-only review of the [inline claim](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L1613-L1626)
on `4e9e9efb` verified 9,250 manifest entries. Case 1036 appeared once
in live JUnit, passed in 41.41 seconds without retry and released its
device, journal entry, CDI file, sockets, claim and slice. Its namespace
disappeared before 1011 began. Credit 1036 only for external containerd.
The mixed run still failed. There is no standalone repeat yet.

### Worker restart selection

Both Kubernetes pins include local in ProvidersWithSSH.
`ef3375a0` allows `--provider=local` for focused diagnostics with
an explicit live fixture. The default stays skeleton. The runner
records the provider and passes it to preflight and both live phases.
All 69 compatibility tests and exact offline selections of 14 restart
cases passed. Require an actual worker restart and the original data
or cleanup assertion for live credit.

### Changes awaiting live verification

For 702, `0dd14435` applies inherited limits to containers. For 809,
814, 824 and 827, `ac1c23eb` configures the parent CPU and memory
controllers. The 32 focused tests used local controls. Verify writable
cgroup v2 delegation and keep 822 as the uncapped control.
Recheck 2562 with `b1ef1725` after the 123-second volume wait.

For DNS scale case 500, `f1b3071b` indexes Service IP ownership.
A local debug sample of 16 allocations and commit checks with 10,000
existing Services took 2.22 seconds before and 40.54 ms after.
Of the focused tests, 52 passed and the existing memory benchmark
needed its own fixture. The 10,000-Service live case remains open.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| PGO 5ae348ce | `/var/tmp/lk13a-5ae348ce.7R3sz4f9/CONTENTS.sha256` | `0d7877ca8ad9db1e9d535e2b124d8a107efb2e3c8011d2d4560e68d289a997c3` |
| 537,538,539,540,541,542,543,545,546,547,548 4cdf2821 | `/var/tmp/lk-envfiles.ahNcRIiG/CONTENTS.sha256` | `8e949f9911da68b4dc1dab8c02652125e11ee83e963fa006d71ef2d8b5a43ed0` |
| 702,809,814,822,824,827 4cdf2821 | `/var/tmp/lkcg.N2bmLVKU/CONTENTS.sha256` | `e499b6843a9fb39d41cc2454ecd376d121252f9fef1655a21be77220902708b4` |
| MAP 1188,1189,1190,1196,1237 18245ff7 | `/var/tmp/lk-expand.VtCSd2yt/CONTENTS.sha256` | `f960e92812f8ae78743afcee05f0540f92a73f87a197140ce13acd41797a7f85` |
| 2241 4cdf2821 | `/var/tmp/lk2241.mSe3TPYn/CONTENTS.sha256` | `00acb89cb7f6f2d1eac9be7ed2d9100f534126b1a9ef92ad2e4db146eb7d981d` |
| 2562 4cdf2821 | `/var/tmp/lk-2562.tkDKxh3j/CONTENTS.sha256` | `e9527d1f0b004d3d9049bf56495882ff72be8c3a34951d508c45e8495fac7d7e` |
| 1036 evidence only | `/var/tmp/lkforce.bep7R7CX/CONTENTS.sha256` | `ff2e5dbd2c75fe16215801021fbff64f0ada4406db52a66e182a465ecf268cfe` |

### Nineteenth checkpoint

**1,172 distinct litek8s candidates, 1,392 exclusions and 180 open cases.**
Of 424 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 205 have new passes and 1,392 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 976 | 224 | 1,200 |
| Extended | 196 | 148 | 344 |
| Planned subtotal | 1,172 | 372 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-29 · Worker recovery and LoadBalancer source addresses

The v1.37.3 diagnostics used seed 137003 and one worker. Exit pairs
show the runner and live checker. Each test used a disposable cluster
or shared an isolated fixture with its listed group.

### Local volume recovery

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `4cdf2821` | 2230, 2231 | Both real static volumes retained device and inode across two liveness restarts. The directory and file consumers remained Ready for 63 and 62 seconds respectively. | 0 / 0 |
| `4cdf2821` | 2241 | With `ef3375a0` and the local provider, the worker agent PID changed from 3126 to 3437. The same Pod and container retained PID 3261. All 64 bytes matched after 20 seconds. | 0 / 0 |

The retained `d715b365` run still failed. A read-only audit found one
live pass per exact name without retries, plus cleanup evidence for
2081, 2082, 2119, 2120, 2156, 2157, 2193, 2194, 2305 and 2306.
Only 2230 and 2231 needed new attempts.

For 2241 the driver and workers used temporary SSH identities inside
the isolated LAN. The systemd alias controlled the real agent on lk3.
The API remained available and the Ready heartbeat advanced. The
driver recorded `--provider=local` in the command and run metadata.

### External and Pod clients

Both pins check the source reported by the real HTTP backend. Compare
the [external client](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1016-L1078)
and the [Pod client](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1221-L1284).
Each used Local traffic policy and the VIP on lk1 with a ready local
backend. This placement does not test frontend failover.

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `4cdf2821` | 331 | A guest-only route put the driver outside the worker /16. The backend saw the original 172.30.77.99 address. All nodes released health port 30001. | 0 / 0 |
| `4cdf2821` | 332 | All 301 requests from 10.42.1.2 on lk2 reached 10.42.0.2 with source 192.168.77.82. The outbound masquerade preceded arrival at the VIP on lk1. | 1 / 1 |

Keep 332 open. Removing masquerade broadly would change unrelated
egress. Compare the [external Service dataplane](../kubernetes-integrations.md#external-service-forwarding)
before changing policy, listener ownership or return paths.

### Volume-mode event and snapshot metrics

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `79e60181` | 2064 | The Filesystem claim bound and the consumer was scheduled. The UID-specific FailedMount event named the incompatible volumeDevices use. All loop devices were released. | 0 / 0 |
| `4e9e9efb` | 1221, 1222 | The dynamic and pre-provisioned snapshots reached Ready. CreateSnapshot, CreateSnapshotAndReady and DeleteSnapshot each advanced by one for each driver. Two Released PVs retained external provisioner finalizers. | 0 / 0 |

Case 2064 verifies `d71c92c7`. The worker rejects the mismatch before
backing access. The observer sampled the bound device 17 times, but
missed the 23 ms Pod lifetime. Sampling alone cannot exclude a transient
mount.

Keep 1221 and 1222 open. The original fixture check exited 1 and API
drain exited 2. Removing two owned classes and two dead sockets after
identity checks cleared the guest checks. The PVs remained until
fixture destruction. The [metrics tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
do not add the PVC to the list used by [mock cleanup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L233-L253).
Check the sequence against stock before deciding scope. Keep the
external provisioner's finalizers intact.

### Health-aware external frontend

[Case 329](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1081-L1172)
uses a single ingress captured before moving the sole backend. Use
`--loadbalancer-owner=external` with bundled Service forwarding. Bind
the dedicated guest listener before publishing its address. Send TCP
to the allocated NodePort only on nodes returning 200 on the allocated
health port. Derive both ports from the Service. Never choose a backend
directly from the test workload.

| Revision | ID | Observation | Exits |
| --- | --- | --- | --- |
| `5ae348ce` | 329 | First pass. The VIP stayed at 192.168.77.90:8081 through lk1, lk2 and lk3. Nine HTTP responses returned 200. | 0 / 0 |
| `5ae348ce` | 329 | Second pass. Health port 30001 selected the correct node for all nine requests through NodePort 30000. | 0 / 0 |
| `5ae348ce` | 329 | Third pass. All nine requests succeeded again. The controller withdrew the listeners and the API drained. | 0 / 0 |

The attempts reused the same three nodes with fresh frontend and
runner guests. Credit 329 once on this extended fixture. The bundled
controller publishes one node independently of endpoint placement.
The plan filter in `e1792199` keeps verified IDs out of open groups.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 2230,2231 4cdf2821 | `/var/tmp/lkbindpair.1CNIZOTr/CONTENTS.sha256` | `7d9c07a511dfa069aeebfa1f60d0609e61973dd73631b36a6aec7dd3931bb767` |
| PGO 79e60181 | `/var/tmp/lk13a-79e60181.Cju8gg96/CONTENTS.sha256` | `a27586682244c08823504bd2800db9617447e4c26d1ead027e417fcb0e4140ba` |
| 332 4cdf2821 | `/var/tmp/lk-lb332.FTRH0lVp/CONTENTS.sha256` | `993058ca9e37ca7832af4c1b11bde7433fbeb07d4865c8ba671523e5eb4642c3` |
| 331 4cdf2821 | `/var/tmp/lk-lb331.lqguZm4L/CONTENTS.sha256` | `0373eb1b3ed7841aa5db3844af1c815b8f231bdd3e04c5e869e59c056425a661` |
| PGO aff32ff2 | `/var/tmp/lk13a-aff32ff2.oiVe8zxq/CONTENTS.sha256` | `f758282c8cc8f5a73d052633cdca3a10079203e7681567701dc1412e4048de63` |
| 1221,1222 4e9e9efb | `/var/tmp/lk-snapmetrics.Tw2VVCN6/CONTENTS.sha256` | `83bf655d4b9c84b514e76292685b4fb844e20ba4280214a5cb744daf7e17977f` |
| 329 5ae348ce | `/var/tmp/lk-elb329.ujkscmgy/CONTENTS.sha256` | `69463dc0cae42911765ea7503cb25ab0eedd6c8b4ebc89521c98487649f30308` |
| 2241 local 4cdf2821 | `/var/tmp/lk2241local.BfXuoVbB/CONTENTS.sha256` | `c586da83de77fa5dd05ffb858a89a9505413c6734ad63ad3c084f46be25d73cd` |
| 2064 79e60181 | `/var/tmp/lk-2064.0A9EtDZa/CONTENTS.sha256` | `9cb834a086e74280abb26dd293667de578c4c77a329c84099791a9d1b20ffc5c` |

### Twentieth checkpoint

**1,188 distinct litek8s candidates, 1,392 exclusions and 164 open cases.**
Of 440 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 221 have new passes and 1,392 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 990 | 209 | 1,199 |
| Extended | 198 | 147 | 345 |
| Planned subtotal | 1,188 | 356 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-29 · Volume recovery and external forwarding

The v1.37.3 diagnostics used one worker and seed 137003 on disposable
Fedora guests. Exit pairs refer to the driver and live checker.
The [run plan](13a-nonconformance-plan-v1.37.3.csv) separates the
external VIP and sample device plugin fixtures.

### Surviving a worker restart

The local provider stopped the worker service through its systemd
alias. The API on lk1 kept PID 2120. Each worker's Ready heartbeat
advanced after restart. Pod UID, container identity, inode and the
digest of the 64 bytes written before the restart all matched after
the upstream 20-second wait. No loop device or mount remained.

| Revision | ID | Local volume | Worker and agent PID | Readback | Exits |
| --- | --- | --- | --- | ---: | --- |
| `79e60181` | 2093 | blockfs | lk2, 3623 → 3953 | 22.40 s | 0 / 0 |
| `79e60181` | 2130 | dir-bindmounted | lk3, 3850 → 4169 | 22.64 s | 0 / 0 |
| `79e60181` | 2167 | dir-link-bindmounted | lk2, 3296 → 3623 | 22.82 s | 0 / 0 |
| `79e60181` | 2204 | dir-link | lk3, 3230 → 3542 | 22.48 s | 0 / 0 |
| `79e60181` | 2317 | tmpfs | lk3, 3542 → 3850 | 22.40 s | 0 / 0 |

### External VIP with a Pod client

Case 332 passed on `79e60181` with driver and live checker exits 0.
E60 combines the health-checked external frontend with exclusive
kube-proxy v1.33.13 Service forwarding on all three nodes. The
[Pod request](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1221-L1284)
to 192.168.77.90:80 went through client-side DNAT and WireGuard.
The backend at 10.42.0.2 on lk1 saw 10.42.1.2 on lk2. A separate
check verified forwarding through the external listener. No same-node
sample occurred.

The earlier bundled run still lost the Pod source on every request.
Keep this result on E60 only. Changing masquerade globally would
also affect unrelated egress. Install `ipset` before running. Its
absence caused proxy cleanup to exit 1. After removing the fixture's
remaining chains, all guests passed IPv4 and IPv6 cleanup checks and
teardown exited 0.

### CSI capacity and stale mounts

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `5ae348ce` | 1225, 1226, 1227 | With storageCapacity false or absent, lk2 accepted the consumer without a capacity object. With storageCapacity true, lk1 advertised 100 GiB and ran the consumer. | 0 / 0 |
| `4e9e9efb` | 1306 | With containerd and crictl, the hostpath volume bound and attached. The requested SELinux level `s0:c0,c1` caused CreateContainerConfigError before the upstream stop. | 1 / 1 |

Each capacity case verified topology, attachment, a node-visible mount
and publish and unpublish calls for the correct UID. The first guest
check and wrapper exited 1 on three dead sockets. After the guarded
fixture cleanup the unchanged checks and teardown exited 0.

In 1306 the consumer never started. One dead socket remained before
guest destruction. Keep `18a9e3f2` as a capability exclusion until
the CRI sandbox, containers and CSI mounts support the requested
context. The bundled runtime also lacks the CRI endpoint for the
[recovery test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L366).

### Extended resources

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `5ae348ce` | 944, 1001 | The API rejected the invalid resource name with 422. The Pod assigned to a node without the driver reported FailedPrepareDynamicResources. Both parallel cases passed. | 1 / 1 |
| `5ae348ce` | 941 | The plugin won the allocation. Its Dev-1 existed only inside the plugin. The consumer timed out with CreateContainerError after 300 seconds. | 1 / 1 |
| `4cdf2821` | 1091, 1092 | 1091 passed. Ten filler Pods on each node left eight allocatable bytes. The extra Pod reported insufficient ephemeral storage. In 1092 both Node status writes returned 409 before RuntimeClass creation or overhead accounting. | 1 / 1 |

Both mixed runs drained. For 941 the plugin left checkpoint metadata
and zero allocatable devices until guest destruction. Verify the
[fixture change](#sample-device-files) in `67b986a9` before credit.

[Case 1092](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/scheduling/predicates.go#L218-L314)
uses resource version zero to add and remove manual capacity.
`90c1ce66` accepts that version for Node status PUT while checking
the UID and preserving the live spec. `6e1784d6` publishes manual
capacity as allocatable on heartbeats. The regression initially saw
no allocatable value for 1,000 units. All 50 focused tests passed.
Recheck the 700-unit filler and refusal of a 200-unit Pod with
250 units of overhead. Verify both fields drain after the test.

### Termination metrics

Case 512 passed on `4e9e9efb` with exits 0 / 0. The command explicitly
exited 139. Only lk1 recorded the container termination with reason
Error. The counter remained at one after deletion. No container
restarted and all 378 proxy reads returned HTTP 200.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4cdf2821` | `affd6dd2d2fe596fd69e2ea5539b02384d1e247d` | `75ca8368510e4f55a282ca569871b58e2d3e37824fec84fe733b63a7cff807a0` |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 1091,1092 4cdf2821 | `/var/tmp/lk-sched1091.OXP3N57e/CONTENTS.sha256` | `4e8ed39ba9deae92955f9a32c6ace801aaf364c849648edaf2d89d420d26d249` |
| 512 4e9e9efb | `/var/tmp/lk-term512.ROaRjZSl/CONTENTS.sha256` | `653cf3c5bd20cd596cc254b4d8c91f6a06e2fd894a6cf229b5cb763f4106e8d2` |
| PGO a0437e15 | `/var/tmp/lk13a-a0437e15.pZC84fJK/CONTENTS.sha256` | `2265ad349a506e39bcf49bf58517d2a1d12289661ce247279f5e2ec3517a9454` |
| 1306 4e9e9efb | `/var/tmp/lk1306.XaY6YVKI/CONTENTS.sha256` | `45ebe26216720a3336eab855c9ffb74f8cad4d6178dbbc4f15442bb4cd5f7c9f` |
| 941,944,1001 5ae348ce | `/var/tmp/lkedra3.ZunRZosE/CONTENTS.sha256` | `ec16d99344b7703a168c12814dc95b7ba5ddc348fe8bb08699892e4f8479325e` |
| MAP 1225,1226,1227 5ae348ce | `/var/tmp/lk1225.YLXYMSgW/CONTENTS.sha256` | `7d734cef3556a82c8e472cc40492b21a50dde3f6709144faaf5a3d40cf1826a8` |
| 332 79e60181 | `/var/tmp/lk-external332.hMrjzrzv/CONTENTS.sha256` | `e24e0a29fd270d1a71a6d628ead7f2f614b117106c1331cce4f9a04bcd09959e` |
| 2093,2130,2167,2204,2317 local 79e60181 | `/var/tmp/lkworker5.rCsOkCA0/CONTENTS.sha256` | `903eab10f5099e436758d94a337de722abf26dad473b2633dfa0454f1f2fe2bc` |

### Twenty-first checkpoint

**1,201 distinct litek8s candidates, 1,393 exclusions and 150 open cases.**
Of 453 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 234 have new passes and 1,393 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 992 | 206 | 1,198 |
| Extended | 209 | 137 | 346 |
| Planned subtotal | 1,201 | 343 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-29 · CSI worker restarts and capacity rejection

The v1.37.3 driver used one worker and seed 137003. Exit pairs refer
to the driver and live checker. The checks ran on disposable Fedora
guests with private networking and per-run credentials.

### Worker restart with real CSI volumes

| Revision | IDs | Observation | Exits |
| --- | --- | --- | --- |
| `79e60181` | 1552, 1553, 1554 | On lk2 the first Pod kept its UID, container, inode and 64-byte digest after 22.50 seconds. Graceful and zero-grace deletion while the agent was down both removed the correct UID mount on recovery. | 0 / 0 |

Each worker restart changed the agent PID and advanced its heartbeat.
All four hostpath driver containers retained their identities. The
initial directory check exited 1 because the driver kept an empty
`state.json`. The follow-up confirmed that no volume, attachment or
mount remained. Drain and teardown exited 0.

Cases 1255 and 1335 passed separately on `79e60181` with exits 0 / 0.
After worker restart the raw block device (7:0) and ext4 volume
returned identical 64-byte digests after 22.33 and 22.36 seconds.
Workload PIDs, Pod UIDs and container IDs remained unchanged while
agent PIDs changed. Both Ready heartbeats advanced.

In 1238 the deployed CSI mock and propagation policy passed on
`79e60181` with exits 0 / 0. The terminating claim stayed protected.
The mounted consumer and its process survived. RPC history reads
succeeded four times before the restart and 93 times after it.
One failed during restart. No early NodeUnpublishVolume occurred.
The first guest check and wrapper exited 1. After guarded removal of
one dead socket on lk2 all checks and teardown exited 0.

On the same revision, 1317 and 1318 passed with exits 0 / 0.
Deletion with zero and 30 seconds of grace respectively took place
while the agent on lk2 was stopped. Both the regular and subPath
mounts matched the container's mounts and disappeared after recovery.
The worker PID went from 3329 to 3939 to 4835.

### Capacity rejection

With tracking enabled, cases 1228–1230 all passed on `5ae348ce`
with exits 0 / 0. For a 1 GiB request the mock advertised 1 MiB,
no capacity and 1 MiB per node respectively. Each matching Pod UID
had both a FailedScheduling event and an Unschedulable condition
identifying insufficient storage. No PV, attachment or consumer mount
appeared. The first guest check and wrapper exited 1 due to three
dead driver sockets. Guarded cleanup, the repeated guest checks and
teardown succeeded.

### Capacity scoring

Cases 1231–1233 passed on `5ae348ce` with exits 0 / 0. All four
consumers had Bound claims, node-visible mount roots and matching
publish and unpublish calls. The first guest check and wrapper again
exited 1 for three inactive sockets. The guarded cleanup, final
checks and teardown passed.

| ID | lk1 | lk2 | lk3 | Placement |
| --- | ---: | ---: | ---: | --- |
| 1231 | 10 GiB | 100 GiB | 10 GiB | lk2 |
| 1232 | 200 GiB | 20 GiB | 20 GiB | lk1 |
| 1233 | 10 GiB | 10 GiB | 100 GiB | lk3 × 2 |

The highest capacity coincided with the only eligible driver node
and required affinity. Keep these as placement and mount regressions.
For independent scoring run the three `controllers::scheduler::tests::csi_capacity`
tests. All passed. With both pools eligible, the competing-pools
test chose the busier node with 100 GiB and switched to the other
node after its capacity rose from 10 to 200 GiB.

### Stock snapshot comparison

The [metrics cases](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
create the claim without adding it to the list in [mock cleanup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L242-L253).
Both pins have this order. The stock v1.37.3 comparison of 1221 and
1222 passed with exits 0 / 0 and matched all three metric increments.
The provisioners exited 12.258 and 12.291 seconds before PVC removal.
On litek8s the mock Pods disappeared 1.845 and 1.774 seconds before
removal. Their exact process exit times are unknown.

Both environments retained two snapshot classes and two Released
PVs. Stock retained both PV finalizers without deletion timestamps.
On litek8s the volumes had deletion timestamps and only the external
provisioner finalizer. No DeleteVolume appeared in the available logs.
Keep the assertions as disposable diagnostics. `ffb02fee` holds them
out of repeatable runs until the live driver can reclaim the volumes.

### Jobs that never finished

On `4e9e9efb` cases 89 and 94 both failed with exits 1 / 1. During
five real minutes the CronJob in 89 created five active Jobs.
Each had a backoff limit of one. The command exited 1 and restarted
up to five times. No failed Job existed for history collection. Case
94 stored a CronJob with `bad-time-zone` and returned HTTP 201.
Both fixtures drained.

The [upstream controller](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/job/job_controller.go#L1666-L1689)
counts regular and init container restarts in Running and Pending
Pods for OnFailure Jobs. The same rule appears in v1.33.13. A local
regression showed the missing FailureTarget. `c0972547` persists
that decision before deleting the Pods and waits for them to stop.
All 53 focused Job and CronJob tests passed. Repeat 89 at actual
minute boundaries and 94 with the zone validation in `517f4132`.

### Preemption during graceful shutdown

[Case 1100](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/scheduling/preemption.go#L314-L470)
failed on `4e9e9efb` with exits 1 / 1. The v1.32 test uses a
79-second preStop sleep and 80-second grace period. All 30 low
priority Pods ran and were preempted. None of the 15 high priority
Pods received a nomination before grace expired. Only seven ever
received one. All 15 eventually ran, but 13 medium priority Pods
were themselves preempted. All 75 Pods and the synthetic resources
drained.

A two-slot reproduction left the second medium Pod without a
nomination. `be095a00` stops charging the victim and its nominee
twice during preemption simulation. Real placement still waits for
device release. All 104 focused tests passed. Repeat the 75-Pod run
and check every nomination before credit.

### Local Block control

Case 2215 passed on `aff32ff2` with exits 0 / 0. The static Block
volume bound before Pod creation. Affinity selected lk2. The agent
reported FailedMount for the correct UID because raw block volumes
require a CSI driver. No container started or volume was published.

### Network prerequisites

Case 327 skipped on `4e9e9efb` with exits 0 / 1. The client and
server ran on different nodes. Kernel 6.8.0-147-generic lacked
CONFIG_NF_CONNTRACK_PROCFS and the executor's `which conntrack` check
failed. The guest setting was 60 seconds. No live CLOSE_WAIT timer
was measured against the expected 3,600 seconds.

The route-only check for 426 returned Network is unreachable on
Fedora, exit 2. It sent no packets. `15c1c2e8` preserves the previous
failure until a dual-stack fixture can reach the public IPv6 target.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 89,94 4e9e9efb | `/var/tmp/lk-cron89.q4kth1dH/CONTENTS.sha256` | `67111b5a2a674ce12d1a3f841212a98549b9838d421be4fbdd5159710bff50a9` |
| 1100 4e9e9efb | `/var/tmp/lk-preempt1100.13yL4J26/CONTENTS.sha256` | `2ade1903b5b0a5ea5d27366b956b8cc9c15cc5556898a4ad5231d76fbc42d0f7` |
| 327 4e9e9efb | `/var/tmp/lk-close327.GhIY92Nn/CONTENTS.sha256` | `9db0a8e18bc04d052fedf356e7804b3a766674953b38e02eac75929558aa0b5f` |
| PGO de069611 | `/var/tmp/lk13a-de069611.QvEeM7K3/CONTENTS.sha256` | `243861af6326c413a088b3f4f29a6de179e853463df2d232bd7cd7e7dd976e25` |
| 1228,1229,1230 5ae348ce | `/var/tmp/lk1228.BbVusIZr/CONTENTS.sha256` | `711d9d9ee877ac236e1c1bea4eb46eadb19cee76c5d849f4557eebda0dee9d4f` |
| MAP 1231,1232,1233 5ae348ce | `/var/tmp/lk1231.Cmg6yCAo/CONTENTS.sha256` | `22e354cba738b6a7a3e0e38e9a4eb188ca67a090f2120193f47a8b7ae7094303` |
| Stock 1221,1222 | `/var/tmp/lk-stock-snap.jeB8LFon/CONTENTS.sha256` | `d4f670fba91b8cfd0950116f58ee817acfd65a5a84922e10cfb265099b665127` |
| 1552,1553,1554 local 79e60181 | `/var/tmp/lkcsirestart.pW6envUZ/CONTENTS.sha256` | `5b2f610bbb09aeacbe6933eb6cd62c3b9e01526b8c9bffb47c857d40ca2c95b5` |
| 1255,1335 local 79e60181 | `/var/tmp/lkcsiblock.69QKKZMH/CONTENTS.sha256` | `0851497ae2b71d08054d6b7ba0944a67d979c13d2f956c5b4acf5e71691cde5f` |
| 1238 local 79e60181 | `/var/tmp/lk1238.1LjUXBti/CONTENTS.sha256` | `e1e007959091c2b3a542dc9c50ffa34307e665b2396db12760776acafc04bb46` |
| 1317,1318 local 79e60181 | `/var/tmp/lk1317.li5cxf45/CONTENTS.sha256` | `e9a11be31e82d892a30eebe26b02b4893ab9cd93458f003f9558ac21b92d7c94` |
| 2215 aff32ff2 | `/var/tmp/lk2215.RWX4juRJ/CONTENTS.sha256` | `9ba0b0d1d307a9cbc52619e39ae98b4c426113dc9a90ff2b695c6b855eeb631f` |

### Twenty-second checkpoint

**1,216 distinct litek8s candidates, 1,396 exclusions and 132 open cases.**
Of 468 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 249 have new passes and 1,396 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 993 | 205 | 1,198 |
| Extended | 223 | 123 | 346 |
| Planned subtotal | 1,216 | 328 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Device allocation and worker verification

These v1.37.3 diagnostics used seed 137003 and one worker on isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### Sample device plugin

With the [disposable fixture](#sample-device-files) in `67b986a9`,
case 941 passed on `5ae348ce` with exits 0 / 0. The preflight initially
rejected the pinned installation packages. After correcting that
check, the test ran once. The plugin won while ten DRA devices were
available on lk1. All 58 observations matched device and inode
64769/85146 in the plugin, on the guest and in the Running consumer.
No extended resource claim status appeared.

After drain there were no outstanding allocations, active sample
sockets or CDI entries. Dev-1, checkpoint metadata and a capacity of
two with zero allocatable remained until guest destruction. Keep
this case isolated.

### Claim scheduling and worker readiness

All five cases passed on `a0437e15` with exits 0 / 0. Temporary
residue cleared without intervention. No driver registrations,
CDI entries, test objects or journal obligations remained.

| IDs | Fix | Verification |
| --- | --- | --- |
| 971, 1026 | `a0437e15` | Both status updates succeeded before scheduling. The Pods ran without generated claims. |
| 987, 1021 | `fd39c88b` | Both Pods remained unscheduled and reported the CEL runtime error for the original selector. |
| 1018 | `0b6b72db` | The assigned Pod stayed Pending for 20.013 seconds with no allocation, successful preparation or container start. |

### Restarting all containers

Cases 705–709 passed on `aff32ff2` with exits 0 / 0. Each Pod
kept its UID, IP and network and IPC namespaces. The
AllContainersRestarting condition cleared after a single reset in
95–197 ms. No process or shim remained.

| ID | Trigger | Verified outcome |
| --- | --- | --- |
| 705 | Exit 42 | Two containers restarted once each. |
| 706 | Exit 1 then 42 | The source restarted twice and its sibling once. |
| 707 | Regular container exited 42 | All four containers restarted. |
| 708 | Sidecar exited 42 | All four containers restarted. |
| 709 | Init container exited 42 | Init and sidecar startup repeated before regular startup. |

### Rebinding and expanding a retained volume

Case 1187 passed on `aff32ff2` with exits 0 / 0. Both consumers
verified real mount roots and per-UID publish and unpublish calls.
The retained volume moved from Released to Available. The rebound
claim initially reported 1 GiB and reached 6 GiB after NodeExpandVolume.
Resize conditions and the old capacity annotation cleared. One dead
socket on lk1 caused exit 1 in the initial guest check and wrapper.
Guarded cleanup, the same checks and teardown succeeded.

### Aggregated OpenAPI and CBOR

Cases 49, 47 and 12 passed on `a0437e15` with exits 0 / 0 and
observability enabled. Case 49 round-tripped all 25 eligible versions
of 27 index entries, including metrics.k8s.io/v1beta1, after
`b265703f`. Case 47 verified the live v1beta1 Flunder, FlunderList,
FlunderSpec and FlunderStatus schemas after `60bb4af4`. The
registration disappeared before the next test.

Both serial cases used sample-apiserver:1.29.2 with etcd:3.7.0-0
and zero restarts. The 1.17 label in case 12 is historical. The
[v1.33.13 manifest](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/utils/image/manifest.go#L228)
and [v1.37.3 manifest](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/utils/image/manifest.go#L216)
select the same image. `e6a77f59` corrects the setup guidance.
Generated and dynamic clients each saw a 415 and a successful
subsequent dry run. The original index returned byte for byte.
Keep the historical deployment timeout visible pending the other
two B36 attempts.

### Local Block rejection across five backings

Cases 2066, 2104, 2141, 2178 and 2290 passed on `aff32ff2` with
exits 0 / 0. The first preflight lacked a verification script and
stopped before Ginkgo. The replacement fixture ran each case once.

| ID | Local backing |
| --- | --- |
| 2066 | ext4 on a loop device |
| 2104 | Bind-mounted directory |
| 2141 | Link to a bind-mounted directory |
| 2178 | Link to a directory |
| 2290 | tmpfs |

All five static Block claims bound before Pod creation. On the node
selected by affinity, each consumer stayed Pending with FailedMount
because raw block volumes require a CSI driver. No volume was
published. All loop devices, mounts and backing files were released.
Use these with the directory control 2215 to check rejection only.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |
| `ac1c23eb` | `51c171997dc846b3cc2307c386a545d42de6db0b` | `e5879938814fd409757fba0f5d142248331b17600726dd1beee2e087443b5dcd` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| PGO ac1c23eb | `/var/tmp/lk13a-ac1c23eb.7wVEzGbn/CONTENTS.sha256` | `13ff4c0ef701f265287cdb98a0ecaba9bbae00c712e9384892e40dffa24bcc8f` |
| 705,706,707,708,709 aff32ff2 | `/var/tmp/lk-restart705.oKBTqoV8/CONTENTS.sha256` | `d5e58521f65266c6c91aac74906b6cb7b0c39ffd2304bc84090e11be6be18708` |
| MAP 1187 aff32ff2 | `/var/tmp/lk-1187.jl1KtGGQ/CONTENTS.sha256` | `9cfd54f7c33f8f9788ea0a562a555ac54c4d488b89b37489799473ece3345d0a` |
| 941 5ae348ce | `/var/tmp/lk941.bYvDDFfC/CONTENTS.sha256` | `59477d674bbe251c7ae06e768586945fe931fea383e4615648d1dc07558eed66` |
| 12,47,49 a0437e15 | `/var/tmp/lk-openapi49.ZIGWaovs/CONTENTS.sha256` | `7e8fed4e211a26efb39a92ef60a2f4d5d2879c245b89ecb186dc0246834266ae` |
| 971,987,1018,1021,1026 a0437e15 | `/var/tmp/lkdra5.m3mivf63/CONTENTS.sha256` | `e374d3dd3bdeb3be34369d7fcd8f90e1b932655e1a7fd362cdd57adc7f9cbf16` |
| 2066,2104,2141,2178,2290 aff32ff2 | `/var/tmp/lk-block5.Mz5B4qAb/CONTENTS.sha256` | `2d9f2502deee98edf2235f65337b6e9ae1d218efd1d607e90f034ef5876cc06f` |

### Twenty-third checkpoint

**1,236 distinct litek8s candidates, 1,396 exclusions and 112 open cases.**
Of 488 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 269 have new passes and 1,396 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,008 | 190 | 1,198 |
| Extended | 228 | 118 | 346 |
| Planned subtotal | 1,236 | 308 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Scheduling and fixture checks

These v1.37.3 diagnostics used seed 137003 and one worker on isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### CronJob time zone

After `517f4132`, case 94 passed alone on `de069611` with exits
0 / 0. The only POST returned HTTP 422 and the upstream IsInvalid
check passed for bad-time-zone. Source inspection located the error
at spec.timeZone. The raw response body was unavailable. No CronJob,
Job, Pod or event was stored and the namespace was deleted. This
case checks rejection only.

### DRA driver lifecycle

Five cases passed on `4e9e9efb` with crun and exits 0 / 0.
All six claims were unprepared and all 11 ResourceSlices disappeared.

| ID | Observation |
| --- | --- |
| 1016 | Three node-owned slices matched the node UIDs and devices. |
| 1015 | The plugin prepared a claim unused by any container. |
| 1019 | Preparation succeeded after the injected failure. Upstream sums v1 and v1beta1 calls. Individual counts were unavailable. |
| 1013 | A single claim survived two restarts and three container IDs. |
| 1022 | Each node ran one consumer with its local device. |

### Pod budgets on crun

After `0dd14435` and `ac1c23eb` all six cases passed with exits
0 / 0 and writable cgroup v2 delegation. The driver checked admitted
resources, child cgroups and container status. All containers became
Ready without restarts. No residual Pod cgroups remained.

| ID | QoS | cpu.max | cpu.weight | memory.max |
| --- | --- | --- | ---: | ---: |
| 702 | Guaranteed | 20000 100000 | 8 | 268435456 |
| 809 | Guaranteed | 10000 100000 | 4 | 104857600 |
| 814 | Burstable | 10000 100000 | 2 | 104857600 |
| 822 | Burstable | max 100000 | 4 | max |
| 824 | Guaranteed | 12000 100000 | 5 | 125829120 |
| 827 | Guaranteed | 10000 100000 | 4 | 104857600 |

These are the parent values. There was no ResizeCompleted event
on creation in case 702. Case 822 was a repeated control for the
parent change. Both children kept unlimited CPU and memory. Count
only five new passes.

### Autoscaling from Pod requests

After `5e2f6cf3` case 208 passed on `4e9e9efb` with exits 0 / 0.
Use three bundled crun guests with two CPUs and 2,560 MiB each
for E12. All five Pods requested 500m CPU at Pod level only.
At a 20% target, total usage of 249.8m yielded 50% utilization
and three Ready replicas from one. At 700.5m and 46%, five became
Ready. Both rescale events succeeded without metric errors. Keep
this separate from the historical containerd setup.

A separate serial run of 812, 813, 815–819, 825, 826 and 828–830
on `ac1c23eb` passed 12/12 with exits 0 / 0. All 24 containers became
Ready without restarts. QoS, default resources, parent and child
limits and weights matched. No workload cgroups remained. All Pods
stayed at observed generation one, so this verifies creation and
defaulting only.

### Exhausted CSI attachment capacity

Case 2562 passed on `de069611` after `b1ef1725` with exits 0 / 0.
The attacher enabled MutableCSINodeAllocatableCount, the driver
requested a ten-second refresh and CSINode had no allocatable value.
All 296 reads matched the same attachment UID, PV, claim, node and
driver. Each returned ResourceExhausted code 8 and omitted attached.
After 124.503 seconds the Pod failed with VolumeAttachmentLimitExceeded.
No mount or container start occurred. The proxy socket cleared without
intervention and all guests passed final checks.

### Conntrack observation

The case 327 audit verified all 319 entries of the previous manifest.
Kernels 6.8.0-147-generic and 6.8.0-155-generic both lack
CONFIG_NF_CONNTRACK_PROCFS. The upstream test discarded the two
probe errors. Independently, inspection of the sole layer of
distroless-iptables:v0.9.10 for linux/amd64 confirmed that both
`which` and `conntrack` are absent. The shared library is present.

| Artifact | SHA-256 |
| --- | --- |
| amd64 | `89f0db4ef87c640d97e77fb8cf2ec6cb48bcb9644c76e2e2e0ccafee1e8dc4d1` |
| tar.gz | `efb3db7d4bb7fc1fa2e3de3f3aa9193d7ea99a24ce46ed06cf3298d851b16da6` |

`99adc427` keeps the skip and 44 upstream passes. Reopen with
a kernel or upstream image that supports the original probe. Verify
the actual connection timer without changing global defaults.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |
| `ac1c23eb` | `51c171997dc846b3cc2307c386a545d42de6db0b` | `e5879938814fd409757fba0f5d142248331b17600726dd1beee2e087443b5dcd` |
| `6e1784d6` | `912f400ecfa352bf93d222910e6b4716c8c847f0` | `c215d7cc9933ec4f21b3b5ea338a99ce1f02849b903e983d1511a9da9ff399c2` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 1016,1015,1019,1013,1022 4e9e9efb | `/var/tmp/lkdralife.7qEC85p1/CONTENTS.sha256` | `1df2fa60218a0cf12a8cdf0e5eea447f1c81bb4d8e2742a29af8981a99f72831` |
| 208 4e9e9efb | `/var/tmp/lk208.bHqxXzSg/CONTENTS.sha256` | `9650fd2650eb63bd02f6bbc3c0c8bb8c473488673d735226b5b3d4f43d2ef1fa` |
| PGO 6e1784d6 | `/var/tmp/lk13a-6e1784d6.GQwOTR5C/CONTENTS.sha256` | `d144cd5f3fa91b4c035bfe2610bac9992cfdcc89e6ae95067a96287d90f58496` |
| 94 de069611 | `/var/tmp/lk-cron94.A0muYUPw/CONTENTS.sha256` | `2839e346b869b6c191893fc07b5c36394707356176b67e3cc3b3604bed280260` |
| 2562 de069611 | `/var/tmp/lk-2562-de.jSzFipDK/CONTENTS.sha256` | `90f90b5f0df6acd6354d4fcc2d212a68c1fadf0df58fa6aa3f8924dfe4abe517` |
| Audit 327 | `/var/tmp/lk-327-audit.GpnUER24/CONTENTS.sha256` | `890a29dd1ba579315b41a48ddc8a608cb59e0448f4717d2e11d6709d3ce3daf2` |
| 702,809,814,822,824,827 ac1c23eb | `/var/tmp/lk-plr702.iUqV8AhB/CONTENTS.sha256` | `5511a380be2ec4f0c052315e1b3e9e9f6d0d691a9a314c2b351bff01b5b8af77` |
| 812,813,815,816,817,818,819,825,826,828,829,830 ac1c23eb | `/var/tmp/lk-plr812.8f3EgzSq/CONTENTS.sha256` | `d6175d642ee3dcfdcb00ded06185f8f3a69206b5f6e706c9474a491aa795d929` |

### Twenty-fourth checkpoint

**1,261 distinct litek8s candidates, 1,397 exclusions and 86 open cases.**
Of 513 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 294 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,026 | 172 | 1,198 |
| Extended | 235 | 111 | 346 |
| Planned subtotal | 1,261 | 283 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Storage and device fixtures

These v1.37.3 diagnostics used seed 137003 and one worker on isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### Two PVs with one CSI handle

Case 1290 passed on `de069611` with exits 0 / 0. The explicitly
reserved Retain PV bound to the second claim with both distinct class
names unchanged. Both consumers on lk3 used separate mounts of the
same handle. The second mount disappeared first and Delete reclaim
finished after the first mount disappeared. API and volume state
drained. One inactive driver socket remained until guest destruction.

**Separate control, exit 1.** Both consumers shared a marker. The
first retained read and write access after removal of the second Pod
and claim. While the first mount remained, the attacher refused to
release the second PV. Removing the first Pod allowed cleanup to finish
with exit 0. Keep the attachment protection. The upstream pass does
not establish continued I/O after full deletion of the second PV.

### Volume metrics

All six E52 checks passed on `5ae348ce` with exits 0 / 0. Cases
2684–2686 used generic ephemeral volumes and 2690–2692 used PVCs.
The Pod and PVC identities, filesystem measurements and two 2 GiB
block device sizes matched the guests. Metrics, mounts and loop
backings cleared. Six inactive CSI sockets remained until the
guests were destroyed.

### API health metrics

Case 297 passed after `7195e92e` on `5ae348ce` with exits 0 / 0.
The upstream parser found nonempty metrics. Independent scrapes before
and after returned HTTP 200 with process_start_time_seconds,
kubernetes_healthcheck and kubernetes_healthchecks_total.

### Device metadata by claim name

The crun run on `4e9e9efb` passed five of seven with exits 1 / 1.
All 12 observed mounts were read-only and matched host inodes and
SHA-256 digests. The eight ResourceSlices disappeared. Case 1054
kept two drivers separate. Cases 1055, 1057, 1058 and 1060 verified
v1beta1 decoding and per-container request visibility.

Cases 1056 and 1059 failed at
[dra.go:981](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L981).
The driver mounted metadata under the generated name instead of
the Pod alias. `cedd528a` follows the
[upstream controller](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/resourceclaim/controller.go#L1083-L1087)
and sets resource.kubernetes.io/pod-claim-name on new claims.
Two regressions failed with missing and stale aliases before the
change. All 48 focused Rust tests passed afterward. Recheck both
cases on a fresh fixture.

### DRA with external containerd

Cases 1047–1049, 1051 and 1020 passed on `5ae348ce` with exits 0 / 0.
Keep this group on E-DRA-CRI. In each two-driver case both drivers
registered on all three nodes, four claims were prepared and the
expected CDI markers appeared. The upstream offerings were both
RPC versions, v1 alone and v1beta1 alone. Logs did not distinguish
the namespaces for 1047 and 1048 or directly record the negotiated
RPC version. `266631ef` separates these requirements from the claim
API version.

Case 1051 used a v1beta1 inline template. In 1020 the driver
unprepared the external claim within 1.29 seconds of Pod deletion.
All 14 claims and 20 slices disappeared.

### Local ingress and backend diversity

Case 339 failed on `5ae348ce` with exits 1 / 1. All three replicas
were Ready, one on each node. The ingress on lk1 could use only the
local endpoint. The transition from ClientIP to None left all 4,530
responses on that backend. The return to ClientIP was never reached.
Drain and teardown succeeded. Verify with more than one eligible
backend on the ingress before attributing the failure to affinity.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |
| `c0972547` | `4e3a16e36ce0fda2d51250c9accb0bda7ff07756` | `e6d7a20c0131e9a65a4940590addf5c4c17307a79d3054dde29f3a3f124e512a` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 1054,1055,1056,1057,1058,1059,1060 4e9e9efb | `/var/tmp/lkdrameta.EPiRZsNs/CONTENTS.sha256` | `1a5b03d38e7bdac93d276ab93839d3e645f868273c3703940ea2569087ea4c8c` |
| 297 5ae348ce | `/var/tmp/lk-sli297.8shCjiqI/CONTENTS.sha256` | `b14a371c6097a778beaff990d4ecb1e0e45f4e8b18f4c06e8fa2b89fe1928d21` |
| 339 5ae348ce | `/var/tmp/lk-lb339.y19L3deN/CONTENTS.sha256` | `5bcc4c8cb3985f077a784c8775c7f46b8e09867b01978197cc3c8c33749309ad` |
| 2684,2685,2686,2690,2691,2692 5ae348ce | `/var/tmp/lk-e52.vEOfGMeO/CONTENTS.sha256` | `e9f5ae36361486dd41c1945f53a26dfcc86b7bc1377d54aa600e429ef6adbdf9` |
| 1047,1048,1049,1051,1020 5ae348ce | `/var/tmp/lkdracri.ZV2upC4J/CONTENTS.sha256` | `e974be469165a90381e4b7d52b185ddce1760c989bc0b8fe3028de2c79cc7b0d` |
| PGO c0972547 | `/var/tmp/lk13a-c0972547.7Kj0KwXY/CONTENTS.sha256` | `043a945b6ac0c80ac8f9c9d9b0eba585c919ee5e85986187c16ce3e36b36cfa5` |
| 1290 de069611 | `/var/tmp/lk-1290.asb4FmdL/CONTENTS.sha256` | `451285b57d9d95d50afe4532a64385db1cc41672d33f196ef6a9e69882380d0f` |

### Twenty-fifth checkpoint

**1,279 distinct litek8s candidates, 1,397 exclusions and 68 open cases.**
Of 531 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 312 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,027 | 171 | 1,198 |
| Extended | 252 | 94 | 346 |
| Planned subtotal | 1,279 | 265 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Storage lifecycle and scheduling

These v1.37.3 diagnostics used seed 137003 and one worker on isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### PVC Unused with real mounts

After `202639bf`, cases 1113 and 1116–1119 passed on `5ae348ce`
with exits 0 / 0 and the temporary propagation policy. This covered
Running and terminal consumers, multiple references, deletion and
reuse. All six consumers reached Running with node-visible mounts
and publish and unpublish calls matching the Pod UIDs. The additional
container namespace sample missed the short-lived terminal Pod.

The mirror missed pause:3.10.2. The fallback digest matched the
pinned index. Five stale sockets caused the initial guest checks and
wrapper to exit 1. Guarded removal, unchanged checks on all three
guests and teardown then succeeded.

Cases 1114 and 1115 passed separately on the same revision without
the policy, exits 0 / 0. The unreferenced bound claim reported
Unused=True. A Pending unscheduled Pod changed it to False, then
deletion restored True. Neither case attached, staged or published
a volume. Two stale sockets caused the first check and wrapper to
exit 1. Guarded removal, final guest checks and teardown succeeded.

### RuntimeClass overhead on a manual resource

Case 1092 passed on `6e1784d6` with exits 0 / 0 after the Node status
update fix in `90c1ce66` and the heartbeat fix in `6e1784d6`. The
version-zero update advertised 1,000 units of example.com/beardsecond
at resource version 191. Allocatable followed at 199. The 700-unit
filler ran. A request for 200 plus overhead of 250 remained Pending
for insufficient units of that resource.

The initial fixture check and wrapper exited 1. Allocatable still
showed 1k immediately after capacity removal. Both fields were clear
at the next heartbeat, version 261. RuntimeClass, Pods and events were
gone. Verify both fields after convergence on subsequent runs.

### DRA consumers on containerd

All seven E61 cases passed on `5ae348ce` with exits 0 / 0.
The fixture verified 21 OCI configurations in 11 test Pods.
Transient scheduling warnings resolved without intervention.
All seven claims, nine slices, plugin sockets and CDI files cleared.

| IDs | Verified behavior |
| --- | --- |
| 1027, 1035 | Class and claim parameters and simple external claim. |
| 1029, 1030 | One claim shared by nine containers and three concurrent Pod reservations. |
| 1031, 1046 | Init containers with inline and external claims. |
| 1032 | One inline claim shared by three containers. |

### Failed CronJob history

Case 89 passed on `c0972547` with exits 0 / 0 in 112.072 seconds.
At 01:27 and 01:28 UTC the OnFailure Pods exited 1 and restarted
exactly once. Both Jobs recorded FailureTarget then Failed with
BackoffLimitExceeded despite zero failed Pods. The first Pod
disappeared before its Job became Failed. The first Job disappeared
after the second failed. Exactly one failed Job remained until
CronJob cleanup. Final inventory matched the baseline.

### CSI limits during scheduling

Cases 1206–1208 passed on `79e60181` after `b313fd42` with exits
0 / 0. The deployed mock used the temporary propagation policy.
All three competitors received the expected volume-count rejection
while the driver was full.

| ID | Limit | Occupants | Competitor after a slot opened |
| --- | --- | --- | --- |
| 1206 | 1 | Persistent | Ephemeral, attached without publication |
| 1207 | 1 | Ephemeral | Persistent, attached without publication |
| 1208 | 2 | Two persistent | Ran, then unpublished |

The supplemental check exited 1 for all three. It required each
competitor to stay unscheduled throughout cleanup. The first mismatch
was in 1207 at resource version 346. The upstream check ends at
the volume limit condition. Once an occupant releases a slot,
scheduling again is correct. Preserve the overstrict check result
and verify rejection only while full. Three stale sockets caused
the initial fixture failure. Guarded removal, final guest checks
and teardown succeeded.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `6e1784d6` | `912f400ecfa352bf93d222910e6b4716c8c847f0` | `c215d7cc9933ec4f21b3b5ea338a99ce1f02849b903e983d1511a9da9ff399c2` |
| `c0972547` | `4e3a16e36ce0fda2d51250c9accb0bda7ff07756` | `e6d7a20c0131e9a65a4940590addf5c4c17307a79d3054dde29f3a3f124e512a` |
| `ffb02fee` | `2f37042aece8a6c29bfb73517c829b90f05df082` | `53d28c1b3ffdc2ed6265e641cba94a11f065de1bb8ca0264702a163449433375` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| MAP 1113,1116,1117,1118,1119 5ae348ce | `/var/tmp/lk-unused.Q3mcuCoa/CONTENTS.sha256` | `54207c11699e8a3851c861da8209ff27fb0fdfb0371002810f0aa0ef0566d8ab` |
| 1114,1115 5ae348ce | `/var/tmp/lk-pending.tqMqMRpH/CONTENTS.sha256` | `021845ae128a97e5ee4b7f067a3e57e73189cb7a9304fc6e8391ac12c2cb3d15` |
| 1027,1029,1030,1031,1032,1035,1046 5ae348ce | `/var/tmp/lkdraclaims.DamI1CJd/CONTENTS.sha256` | `d78438d09f037bead0210de0173afdea40fba3bdaadf2517ed0a73e8a2e1b4ff` |
| MAP 1206,1207,1208 79e60181 | `/var/tmp/lk-limits.KQhqpgRf/CONTENTS.sha256` | `213413078af7536969dfb307c8ab48fa458270e2d93dfbac0f51e53ceb67885e` |
| PGO ffb02fee | `/var/tmp/lk13a-ffb02fee.uX8yijRo/CONTENTS.sha256` | `38f2c51253d41c0df4df675374c9067339d37870bf9de359a696482987f98db5` |
| 1092 6e1784d6 | `/var/tmp/lk-over1092.vs3POrli/CONTENTS.sha256` | `7c8472b5fa52cb6974a472e6ab2234b232f6fe884991dbd9004c41a1cbb49240` |
| 89 c0972547 | `/var/tmp/lk-cron89.H9a10M03/CONTENTS.sha256` | `711d9a3c4309a62ad92e81f4ec6c5be7997f64b67a83616094ebfa69fbd0b40a` |

### Twenty-sixth checkpoint

**1,298 distinct litek8s candidates, 1,397 exclusions and 49 open cases.**
Of 550 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 331 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,029 | 169 | 1,198 |
| Extended | 269 | 77 | 346 |
| Planned subtotal | 1,298 | 246 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Sharing and recovery

These v1.37.3 diagnostics used seed 137003 and one worker on isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### DRA reuse on containerd

All six E62 cases passed on `5ae348ce` with exits 0 / 0. The fixture
verified six registrations, CDI configurations for 15 Pods and
preparation and release. All 11 claims, six slices, plugin sockets,
CDI files and namespaces cleared.

| ID | Observation |
| --- | --- |
| 1023 | The allocation cleared before claim deletion. |
| 1024 | Creating the missing DeviceClass allowed scheduling. |
| 1025 | Restoring the selector allowed scheduling. |
| 1033 | Five sequential allocations did not overlap. |
| 1034 | One claim held five concurrent reservations. |
| 1037 | The consumer received both existing and new claims. |

### CockroachDB on larger guests

Case 153 passed on `5ae348ce` in 294.734 seconds with exits 0 / 0.
The previous run had hit a guest OOM kill. Use three bundled guests
with two CPUs and 2,560 MiB each. Available memory stayed at or above
1,638 MiB in the samples. No warnings or OOM kills were observed.

The three members bound distinct 1 GiB local-path claims, discovered
each other through headless DNS and were Ready before and after the
restart. The upstream UPSERT on member 0 and read on member 2 passed.
Individual SQL output was unavailable. No Pods, volumes, claims or
test namespaces remained.

### Priority preemption under load

After `be095a00`, case 1100 passed on `ffb02fee` with exits 0 / 0.
All 30 low-priority Pods reached Ready and were chosen for graceful
preemption. All 15 high-priority Pods received nominations before
forced deletion and later reached Ready. Exactly 15 medium Pods were
assigned and 15 remained unbound. None were preempted.

Runner staging was corrected before execution. An auxiliary wait for
a changed Ready timestamp timed out. Lease renewals confirmed
heartbeats and both capacity and allocatable returned to baseline.
All 75 Pods, PriorityClasses and workload containers cleared.

### DRA driver replacement

All five E63 cases passed on `5ae348ce` with containerd and exits
0 / 0. In 1014 the old driver survived a failed update. Case 1041
switched drivers successfully and 1042 did so with a socket path of
105 bytes. In 1043 the pending Pod recovered after registration.
Case 1044 reused the same socket paths with new inodes after a
2.16-second gap.

The run distinguished 11 driver Pod UIDs, verified CDI for all five
consumers and observed preparation and release without in-place
restarts. All five claims, seven slices, sockets, CDI files and
namespaces cleared. Keep 1041 and 1043 in the priority set after
their move from E08.

### Direct WebSocket port forwarding

Cases 227 and 231 passed on `79e60181` with exits 0 / 0 using
`v4.channel.k8s.io` and binds to `0.0.0.0:80` and `localhost:80`.
Both servers logged `def`. The observer recovered before the exchanges
and saw both port announcements and a ten-byte response on channel 0.
Its SSH connection closed during teardown. All owned ports cleared.

**Use these cases for setup and initial data exchange only.** The
[pinned comparison](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/kubectl/portforward.go#L494-L508)
returns an error on equality. Both clients stopped at the first chunk.
Neither demonstrated receipt of all 100 bytes. Pair them with the
local relay test in `28b9cdb5`, which checked ten ordered chunks under
backpressure and a normal close. All four focused Rust tests passed.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `ffb02fee` | `2f37042aece8a6c29bfb73517c829b90f05df082` | `53d28c1b3ffdc2ed6265e641cba94a11f065de1bb8ca0264702a163449433375` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 1023,1024,1025,1033,1034,1037 5ae348ce | `/var/tmp/lkdrareuse.YF5ZseLd/CONTENTS.sha256` | `5c35e739c676984971e7b322b26953b44d7be17c71fde029c9eaa06ba26a8ca2` |
| 1014,1041,1042,1043,1044 5ae348ce | `/var/tmp/lkdraswap.9bL3QIFP/CONTENTS.sha256` | `e3843995303d3a33370d1e7632799f479a89d3e7a4d7a4ab30af1faad11378aa` |
| 153 5ae348ce | `/var/tmp/lk-db153.OuyqrBzX/CONTENTS.sha256` | `56a6cfe0371168a8aba122e972c9c7d7afe971d418e10d256674137f40ee8484` |
| 227,231 79e60181 | `/var/tmp/lk-ws227.VTYwtrD3/CONTENTS.sha256` | `b809388fa84ac23970414e8cdb83779d4599f5ecd1b96ebf6335040da4bfc4c7` |
| PGO cedd528a | `/var/tmp/lk13a-cedd528a.RDvrMJeQ/CONTENTS.sha256` | `3691478d03d3a962d3bc90f7d7d6baa08eaba4cbc09314692365d37d7f8af702` |
| 1100 ffb02fee | `/var/tmp/lk-1100.FLGu8ONQ/CONTENTS.sha256` | `25bd8b67ac1a7aeb1ec55a6fc9c1179a4da413d2f83d5d1f2dbbd5b88e844c38` |

### Twenty-seventh checkpoint

**1,313 distinct litek8s candidates, 1,397 exclusions and 34 open cases.**
Of 565 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 346 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,033 | 165 | 1,198 |
| Extended | 280 | 66 | 346 |
| Planned subtotal | 1,313 | 231 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · Fixture checks

These v1.37.3 diagnostics used isolated Fedora guests, one worker
and seed 137003. Exit pairs refer to the driver and live checker.

### Hostpath volume limit

Case 1346 passed on `79e60181` with exits 0 / 0. The driver and
CSINode both reported ten slots. All 11 claims bound, ten filesystems
were mounted at once and the eleventh Pod remained Pending with a
volume limit event. This rules out a provisioning delay as the cause.
The test deleted that Pod before a slot opened, so it did not verify
rescheduling. The API inventory returned to baseline. One inactive
socket remained until the guest disk was destroyed.

### One Pod using both device interfaces

Case 1028 passed in 47.51 seconds on `5ae348ce` with containerd,
the [sample device fixture](#sample-device-files) and exits 0 / 0.
The same Running Pod used the Device Plugin allocation and a prepared
external DRA claim. The plugin, guest and consumer saw the same
`/tmp/Dev-1` device and inode in 41 samples. CDI, reservation and
unprepare were verified. `extendedResourceClaimStatus` stayed absent.

The binding and policy cleared in that order. No active sockets,
allocations, CDI files or DRA resources remained. The empty device
file, historical socket records and capacity two with zero allocatable
remained until guest destruction. Run 1028 separately in E64.

### Inline claim metadata on crun

Cases 1056 and 1059 failed on `4e9e9efb` because the driver placed
metadata under a generated claim name. The Pod could not find its
template path. `cedd528a` sets the local claim name on creation even
if the template had a stale value. Two regression tests failed before
the fix and all 48 focused tests passed afterward. Ship for stable
device metadata paths. Risk is low and limited to new template
claims. Existing claims retain their original annotations.

Both cases passed on `cedd528a` with exits 0 / 0. Case 1056 offered
v1beta1 and v1alpha1 and 1059 offered only v1beta1. Both claims had
the correct Pod owner and `resource.kubernetes.io/pod-claim-name`
set to `my-inline-claim`. The read-only file under
`resourceclaimtemplates/my-inline-claim/my-request` matched the
driver, inode, digest and v1beta1 generation 1. Unprepare and cleanup
completed. The five passing controls were left out.

### Kubectl stdin and restart checks

Cases 253, 254, 266 and 267 passed on `79e60181` with exits 0 / 0.
Both OnFailure cases delivered “abcd1234” with `stdinOnce=true`,
exited 42 and restarted. The expected CLI timeout came after 120.28
and 120.43 seconds respectively. Case 254 also verified deletion
with `--rm`. Its transport was unconfirmed due to late tracing.

Cases 266 and 267 verified stdin, EOF, logs and keeping stdin open
after detach following `afbc1b5a`. All six inline attaches used
WebSocket v5. No SPDY fallback was observed. The final inventory
matched the baseline.

### CBOR repeat check

Case 12 completed three passes at identical capacity on `a0437e15`.
The remaining two attempts reached Deployment readiness in 23.704
and 23.568 seconds. Both used sample-apiserver:1.29.2 and etcd 3.7.0-0
without restarts. Each recorded two HTTP 415 and two HTTP 201 responses
across the generated and dynamic clients, exits 0 / 0 and full API
inventory recovery. The historical deployment timeout did not recur.
Neither repeat adds a candidate. Cases 47 and 49 were left out.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 1028 5ae348ce | `/var/tmp/lkdracoexist.JhorLVD9/CONTENTS.sha256` | `c052151c98dbdbc359f310e02baefd9672ca784890e826724781873131804734` |
| 253,254,266,267 79e60181 | `/var/tmp/lk-cli253.UucmjczM/CONTENTS.sha256` | `7d43e65b1d17d5feaed3f27259b0bb03d59f61e180668e5ac3ddd2cdce01c414` |
| 1346 79e60181 | `/var/tmp/lk-1346.gg5ZG4YE/CONTENTS.sha256` | `34bdf852c84e3742f2009b7836b8735b1ba08269dd8a89d8f05ae5f346367a47` |
| 12 a0437e15 | `/var/tmp/b36.jHlcQkVJ/CONTENTS.sha256` | `5f65cb87e91da7efcfc62fc9285138a3a336f78f9ba4d1f40d2f56d201072ddc` |
| 1056,1059 cedd528a | `/var/tmp/lkdratpl.rIHs1iAl/CONTENTS.sha256` | `dd9f8efaded0c00561fc7b28708dfebc50637bbaaf5c781839fb7af7d41cd962` |

### Twenty-eighth checkpoint

**1,321 distinct litek8s candidates, 1,397 exclusions and 26 open cases.**
Of 573 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 354 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,037 | 161 | 1,198 |
| Extended | 284 | 62 | 346 |
| Planned subtotal | 1,321 | 223 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · LoadBalancer traffic

These v1.37.3 diagnostics used one worker, seed 137003 and isolated
Fedora guests. Exit pairs refer to the driver and live checker.

### Local affinity with three eligible backends

Case 339 passed on `5ae348ce` with exits 0 / 0. The same build had
returned one backend for all 4,530 requests with one Pod per node.
Local policy left only the ingress node's Pod eligible.

For B70 set `SPEC12_BUNDLED_HA=1` on three disposable guests. Verify
that each serves healthy, Ready APIs with Raft and the same cluster
UID. Before execution reserve lk2 and lk3 with
`node-role.kubernetes.io/control-plane:NoSchedule`. Confirm that lk1
owns the ingress and hosts all three Ready backends. Remove the two
taints before teardown. Leave the Service and replicas unchanged.

The first batch after each transition retained the prior behavior.
In the confirming batches, backend logs showed 9, 5 and 1 requests
with None and all 15 on the second backend with ClientIP. The client
report omitted individual responses. Both taints and all guests were
removed.

### Cluster rollout traffic

Case 343 passed on `cedd528a` with exits 0 / 0. All 51 host samples
showed no competing guests or builds. Host idle capacity before the
test was 26.55 of 28 CPUs, just below the earlier 26.6 cutoff. Guest
idle exceeded 99%. Initial and final HTTP checks succeeded. Every
revision reached three Ready Pods. Each interval independently met
the upstream 95% requirement with no HTTP errors.

| Revision | Successful / total | Network errors | Success |
| --- | ---: | ---: | ---: |
| 1 | 4013 / 4035 | 22 | 99.45% |
| 2 | 2219 / 2240 | 21 | 99.06% |
| 3 | 3891 / 3909 | 18 | 99.54% |
| 4 | 2276 / 2293 | 17 | 99.26% |
| 5 | 3382 / 3395 | 13 | 99.62% |

These are the upstream counters. The 91 network errors remain
unattributed. Samples showed two or three Ready endpoints through
the rollouts. The LAN observer saw 13 TCP resets during the intervals
without consistent alignment to endpoint changes. The retained
counters have no individual request timestamps or error details.
Capture the client errors alongside endpoint transitions on the
release run before attributing the losses. No guest OOM occurred and
all guests and private ports were released.

### Regression selection

The revised [Local affinity fixture](#local-affinity-with-three-eligible-backends)
moves 339 from B20 to B70. The pinned binary selected 44 cases
in B20 and one in B70. `19653ee6` distinguishes Local from
Cluster placement in the catalog. Keep the high-availability setup
isolated from workloads that require several schedulable nodes.

### Unverified local storage cases

The 23 remaining B18 cases each have 23 passes and 136 unspecified
entries in the 159 archived Kubernetes reports. These are upstream
results only. In the litek8s catalog, volume binding blocked the first
attempt on `25422ea4`. On `e6a3b3da`, a generic mount rejection produced
green JUnit entries without establishing the required behavior. The
latest attempt stopped before execution. The other matching passes in
the retained workspace reports all have `DryRun=true` and confirm only
test selection. Keep these cases open until independent evidence covers
the exact IDs, assertions and cleanup.

### Why 1,397 cases are outside the regression set

These are scope decisions. They include 694 P0 cases, so retain
their priority when a prerequisite changes. The [decision register](../../compat/nonconformance-scope-v1.37.3.csv)
gives the source and reopening condition for each ID. For example,
a local CSI volume cannot validate Azure Disk migration. A working
migration fixture would justify reopening the affected tests.

| State | Cases | P0 | Example reason |
| --- | ---: | ---: | --- |
| `fixture` | 721 | 426 | The upstream driver requires a specific provider and real storage operations. |
| `capability` | 340 | 126 | Native NFS and iSCSI require volume paths beyond the current worker implementation. |
| `pattern` | 168 | 131 | A recreation test excludes pre-provisioned volumes. |
| `opt_in` | 89 | 3 | The feature defaults off upstream and the required DRA accounting or API is absent. |
| `component` | 64 | 7 | The test scrapes a standalone controller-manager Pod. |
| `legacy` | 8 | 1 | The worker does not install FlexVolume executables. |
| `disabled` | 5 | 0 | An unconditional upstream skip prevents the assertion. |
| `removed` | 2 | 0 | The discovery table names retired SelfSubjectReview versions. |

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| 339 5ae348ce | `/var/tmp/lk-ha339.1xPhE5oz/CONTENTS.sha256` | `2b66bb540fc169ded0cb88af9fa1b9fcad3672d11d5bfd2fd0736f52edbec09d` |
| 343 cedd528a | `/var/tmp/lk-cedd343.KwIzqfRf/CONTENTS.sha256` | `ea950969c48ac29cd24b649198df2923eccc92dd2edfcf03ef7ade2d76b2c6d3` |

### Twenty-ninth checkpoint

**1,323 distinct litek8s candidates, 1,397 exclusions and 24 open cases.**
Of 575 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 356 have new passes and 1,397 have scope decisions.
These figures span revisions. No full sweep ran.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,039 | 159 | 1,198 |
| Extended | 284 | 62 | 346 |
| Planned subtotal | 1,323 | 221 | 1,544 |
| Review | 0 | 1,200 | 1,200 |

## 2026-12-30 · DNS at scale

Case 500 appears in both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/dns_scale_records.go#L59-L102)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/dns_scale_records.go#L59-L102).
All 159 archived CI entries were unspecified. The single creation
worker alternates between two namespaces until each holds 5,000
Services. The test then samples 500 names. Each must resolve to
exactly its assigned ClusterIP. Service creation alone provides no
DNS verdict.

The earlier attempt on `25422ea4` stopped near 2,769 Services after
1,200 seconds. `f1b3071b` indexed address ownership to avoid decoding
the entire Service collection during allocation and commit. The
focused rerun used `cedd528a`, one worker and seed 137003.

### Capacity and isolation

The first preflight verified three Ready nodes, working cluster DNS and
65,532 free Service addresses. The dedicated-host check saw three other
guests in all 117 samples over 116 minutes. Their use ranged from 0.82
to 14.49 logical CPUs. The fixture was dismantled and its ports released.
The driver never started. No test Service was created or queried.

A separate capacity check found seven quiet physical cores, 30.1 GiB
available memory and 477 GiB free storage. The other guests could use
any CPU. A functional check with CPU affinity on the new guests can
verify DNS responses under those conditions. Reserve speed and resource
comparisons for a dedicated host.

### Functional result

Case 500 passed on bundled crun with three other guests on the host.
The three KVM nodes each had two vCPUs, 2,560 MiB RAM and separate
48 GiB OS and data disks. The driver had two vCPUs, 3,072 MiB and
one 48 GiB disk. The node CPU pairs were 3/5, 4/11 and 7/13, and
the driver used 9/23. Only the test guests were pinned and given
lower CPU and I/O priority. At least 25.3 GiB of host memory remained
available. No guest OOM was observed.

The observer recorded all 10,000 numbered Services in order with
10,000 distinct addresses, 5,000 in each namespace. The creation
window was 497.736 seconds. All 500 DNS assertions passed, with
500 successful Pod exec connections in the 23.797-second helper
window. Driver, serial Ginkgo, live checker, JUnit validation, drain
and teardown exited 0.

### Evidence limits

The Service and namespace observers stopped during bulk deletion.
Independent end-state checks confirmed the original Service UIDs and
addresses and a healthy cluster. The test validated each DNS result
internally. The individual answers were not recorded separately. All
owned guests, processes and 11 private ports were released.

Use this case for functional regression on an enlarged cluster.
A pass checks address uniqueness and DNS resolution under load when
paired with the inventory checks. Keep the timing samples separate
from any dedicated-host performance baseline.

### Private evidence

The Fedora builds verified the patched Git trees by content. Linux musl
release builds used Rust 1.100.1 and PGO. The separate shim SHA-256 was
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revision | Tree | Server SHA-256 |
| --- | --- | --- |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Run | Fedora manifest | SHA-256 |
| --- | --- | --- |
| Preflight 500 cedd528a | `/var/tmp/lk-cedd500.8wCECoKP/CONTENTS.sha256` | `2a5399695394fecf93ed036a38afe2d14171dce6b57c96ffa44445b2e3e1b4d2` |
| 500 cedd528a | `/var/tmp/lk-func500.v9RxC50k/CONTENTS.sha256` | `d9c2af475dda41d0df31f9b360368fbe13f6fdf567cbb1b7e555d9d827d34c16` |

## 2026-12-30 · External NodePort lifecycle

Three disposable Fedora nodes ran litek8s `cedd528a` with exclusive
external Service routing and kube-proxy v1.33.13 in iptables mode.
The unmodified v1.37.3 suite selected 303, 308 and 448 with seed
137003 and one worker. No tests skipped.

| Profile | IDs | Live result | Driver / checker |
| --- | --- | --- | --- |
| E-proxy | 303, 308, 448 | 303 failed. 308 and 448 passed their assertions. | 1 / 1 |

- **303.** Service, EndpointSlice and DNAT changed to port 9090.
  The client kept receiving replies from 8080 and none from 9090.
  A UDP client reusing its source port can keep reaching the old port.
  The [v1.33.13 cleanup](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/proxy/conntrack/cleanup.go#L108-L144)
  compares only the reply IP for NodePorts. The
  [v1.37.3 cleanup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/proxy/conntrack/cleanup.go#L112-L154)
  also checks the port. Compare these versions on the same litek8s build.
  Both use netlink. The missing guest conntrack CLI limits observation.
- **308.** The same client switched from `pod-server-1` to `pod-server-2`
  when the backend changed.
- **448.** The terminating local endpoint remained serving and handled
  ten hostname requests. Keep this external routing result separate from
  bundled S11 peer access.

Ginkgo, summary and strict JUnit checks also exited 1. Drain, fixture
checks and teardown exited 0. Proxy cleanup encountered missing `ipset`
on lk1. Destruction of the guests and release of resources were verified.
Install `ipset` in advance on all three nodes for the repeat. No pass
credit from this mixed run.

Private Fedora manifest `/var/tmp/lk-eproxy.JkTHAn31/CONTENTS.sha256`
covers 313 entries. SHA-256
`ad2dd284fe9e3ebb5483ce0889ed50df8cdec6902d47d676a412802e40a7a026`.

### External kube-proxy v1.37.3

Three separate upstream v1.37.3 selections passed on Fedora x86_64 with
litek8s `cedd528a`, seed 137003 and one worker. All three disposable
crun guests used `--service-dataplane=external`, direct API connections,
iptables and Pod CIDR `10.42.0.0/16`. Install ipset 7.19 before startup.
Verify exclusive Service ownership, rule sync and zero proxy restarts.

| Profile | ID | Observed transition | Driver / checker |
| --- | --- | --- | --- |
| E-proxy-137 | 303 | Fixed-source UDP replies switched from 8080 to 9090 on the same backend. | 0 / 0 |
| E-proxy-137 | 308 | UDP replies switched from `pod-server-1` to `pod-server-2`. | 0 / 0 |
| E-proxy-137 | 448 | The serving, terminating local endpoint received ten TCP hostname requests. | 0 / 0 |

Ginkgo, strict JUnit, summary and drain each exited 0 without skips.
Proxy cleanup and guest teardown succeeded. Credit three external
passes. The bundled UDP listener gap and S11 behavior remain unchanged.
The [replay records](../../compat/nonconformance-replays-v1.37.3.csv)
retain those original limitations. Use `pass_config` for the verified
fixture. The plan filter rejects bundled replay and the older proxy.

| Artifact | SHA-256 |
| --- | --- |
| Server | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |
| Shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| kube-proxy v1.37.3 | `d7b43ad09a18b5e32c92b804a33a3775d865bda1f09a8a2a56aee47844fcc1c7` |
| Fedora `/var/tmp/lk-proxy137.r0NnGeUm/CONTENTS.sha256` (552 entries) | `fee63f427cfb5a99191a30d95d164c7b04391f088022fee62dc023216f8840e4` |

### Device and local volume prerequisites

Six focused Rust controls passed at `7e32e0ca`. No new upstream pass
or exclusion follows from these checks.

- **1011.** The [1.34+ test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L509-L568)
  passed in 10 archived CI reports. It requires immediate Pod removal
  followed by claim deletion and same-name replacement while the old
  device remains prepared. The node journal blocks a replacement UID
  after restart. The [controller](../../src/kube/controllers/dra.rs#L1144-L1192)
  releases a reservation when the protected Pod disappears. Removing
  its finalizer early could let a second claim reserve a device still
  in use. Keep the failure open until the scheduler can track ownership
  through deletion and restart, independently of the Pod and claim.
  The controls covered journal recovery, unprepare after finalizer
  removal and contention across WAL replay.
- **2609–2615.** Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/persistent_volumes-local.go#L92-L108)
  and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/persistent_volumes-local.go#L92-L108)
  supply a blank loop device in Filesystem mode. There were 44 CI
  passes each for 2609–2611 and 2614–2615 and 23 each for 2612–2613.
  [Upstream](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/local/local.go#L354-L380)
  formats and mounts the device. The [static local path](../../src/kube/controllers/local_volume.rs#L288-L308)
  requires a directory. Preformatting would repeat the already covered
  prepared filesystem cases. Controls verified claim UID and node
  checks, rejection of unsupported backing and separate raw Block
  rejection. No disks were modified. Start with 2610 on an explicitly
  assigned disposable loop device, then 2615 for persistence, 2609
  and 2614 for reads and sharing, and 2611–2613 for group ownership.
  Require exclusive device identity, proof of blank backing before
  formatting, reuse without formatting and release after the last user.

### Embedded CSI callback verification

Four independent v1.37.3 selections passed on isolated Fedora KVM
guests with litek8s `cedd528a`, the [mount fixture](#embedded-csi-mock-with-a-disposable-filesystem)
from `4d7777ef`, seed 137003 and one worker. Retain the original
[fsGroup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_mount.go#L40-L86)
and [retry](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L55-L170)
callbacks. The archived CI sample has 44 passes per group case and
23 per retry case.

| Profile | ID | Observed behavior | Driver / checker |
| --- | --- | --- | --- |
| E-mock-hook | 1124 | Both stage and publish carried the Pod group 18825. | 0 / 0 |
| E-mock-hook | 1123 | Both RPCs omitted the group. The mounted filesystem matched Pod group 11806. | 0 / 0 |
| E-mock-hook | 1212 | Three `DeadlineExceeded` stage responses, then success. | 0 / 0 |
| E-mock-hook | 1213 | Three `InvalidArgument` stage responses, then success. | 0 / 0 |

Each Pod reached Running. Device and inode matched across the source,
mount target and consumer. Ginkgo and strict JUnit checks passed without
skips. Unpublish and unstage succeeded before graceful helper shutdown.
The policies, guests, disks, credentials and 11 ports were released.
Credit only these four selections with the helper. The ordinary embedded
mock still creates a directory without a mount.

Fedora `/var/tmp/lk-csihook.AUzQQbvm/CONTENTS.sha256` covers 659 files.
SHA-256 `a807d07cb95c2acff88908b95b9e9d3dea57d1d391775d4e51ad923b59dc503d`.

### UDP NodePort delivery and withdrawal

The [granular checks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/networking.go#L162-L526)
and [mixed-protocol update](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1350-L1415)
also appear in [v1.33.13 networking](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/networking.go#L162-L526)
and [Services](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/service.go#L1314-L1379).
The archived CI sample contains 68 passes per case except 421 (47)
and 438 (44). Run each separately on the [external proxy](#external-kube-proxy-v1373).
Three fresh Fedora crun guests ran `cedd528a` with one vCPU, 512 MiB
RAM and two 8 GiB disks each. The v1.37.3 suite used seed 137003 and
one worker.

| Profile | ID | Verified traffic | Driver / checker |
| --- | --- | --- | --- |
| E-proxy-137 | 415 | The Pod reached all three UDP backends via ClusterIP and then NodePort. | 0 / 0 |
| E-proxy-137 | 412 | The host-network client reached all three over both paths. | 0 / 0 |
| E-proxy-137 | 408 | The endpoint client reached all three, including itself. | 0 / 0 |
| E-proxy-137 | 417 | The host-network client reached ordinary Pod backends via UDP NodePort. | 0 / 0 |
| E-proxy-137 | 421 | All backends replied before deletion. None of ten subsequent requests got a reply. | 0 / 0 |
| E-proxy-137 | 416 | HTTP and UDP reached all three host-network endpoints through both paths. | 0 / 0 |
| E-proxy-137 | 438 | TCP kept NodePort 30000 and UDP acquired 30001. Both worked on Service port 80. | 0 / 0 |

All seven passed Ginkgo, live and strict JUnit checks. Proxy cleanup,
guest teardown and release of all 13 fixture ports succeeded. Keep the
bundled failures and the separate LoadBalancer prerequisites for 334,
336 and 337. Fedora `/var/tmp/lk-nodeport.ZCXEiKB4/CONTENTS.sha256`
covers 1,055 entries. SHA-256
`c8e150215949960d46dcebad354721ecc79a42e9b139b21ba245da9c18f89277`.

### VolumeAttachment replacement control

Cases 1176 and 1178–1181 use a [calculated name](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/volume/fixtures.go#L213-L235)
that repeats when the same volume is attached to the same node again.
The [local regression](../../src/kube/controllers/csi.rs)
`late_status_patch_cannot_mark_a_reattached_volume_ready` retires the first
attachment and creates another with an identical spec and a new UID.
A versionless status patch to the old name returned 404 and left the
replacement unchanged. The same patch to the current name set
`attached=true`. Retain per-attachment names. This control gives no
upstream credit for any of the five cases.

### CSI capacity recovery

The [v1.33.13 tests](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_storage_capacity.go#L60-L72)
also cover all three binding variants. Each has 44 archived CI passes.
The [v1.37.3 checks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_storage_capacity.go#L252-L282)
can accept an incomplete watch without checking the annotation. Require
a complete trace of `volume.kubernetes.io/selected-node` by claim UID
and resource version through deletion.

Three independent runs on Fedora used `cedd528a` with the [mount helper](#embedded-csi-mock-with-a-disposable-filesystem)
from `4d7777ef`, seed 137003 and one worker. Both watches agreed on all
UIDs and resource versions. Each first CreateVolume returned
`ResourceExhausted`. Each retry succeeded and the Pod reached Running.
The source, publish target and consumer had matching mount identities.

| Profile | ID | PVC watch | Driver / checker |
| --- | --- | --- | --- |
| E-mock-hook | 1234 | Immediate binding, 12 events. No node annotation. | 0 / 0 |
| E-mock-hook | 1235 | Late binding without topology, 12 events. Selected lk1 at version 537 and retained it through deletion. | 0 / 0 |
| E-mock-hook | 1236 | Late binding with topology, 14 events. Selected lk1 at 821, cleared at 827, selected lk1 again at 828. | 0 / 0 |

Rescheduling in 1236 did not require a different final node. All three
passed Ginkgo and strict JUnit checks. Deletion succeeded, including
two successful DeleteVolume calls each for 1234 and 1236. The policies,
guests and 11 fixture ports were released. Fedora
`/var/tmp/lk-capacity.b1ChTXby/CONTENTS.sha256` covers 574 entries.
SHA-256 `5f322ca8085ea785aa1400c07058e0a611bdbde77d0931f3b848039ce9c184f1`.

### CSI cleanup after a failed unstage

Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L237-L306)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
wait for deletion of the first Pod before creating another on the same
claim. The mock rejects NodeUnstageVolume until the second Pod runs.
Case 1215 uses InvalidArgument and 1216 uses DeadlineExceeded. Each
has 23 archived CI passes. Both selected exactly one test offline.

On Fedora, 1215 failed on `cedd528a` with the `4d7777ef` mount helper,
seed 137003 and one worker. The first Pod reached Running with matching
source, target and consumer mount identities. NodeUnpublishVolume
succeeded and the target disappeared. The staging directory remained.
After 73 InvalidArgument responses, `storage.litek8s.dev/csi-pod-cleanup`
still held deletion. The 300-second wait expired before the second Pod
was created. Driver, Ginkgo, live checker, summary and strict JUnit all
exited 1. Deferred cleanup was interrupted after failure and the API
did not drain. No finalizers were removed. Policy, guests, disks and all
11 ports were released. Fedora manifest
`/var/tmp/lk-unstage.XEaTXblW/CONTENTS.sha256` contains 339 entries.
SHA-256 `d19dbcfe4696bb5dffdc625b5d7011506f9d5fd9da302a91aa6fe9bcdd30c5eb`.

Case 1216 did not run. Both remain under review. Without a VolumeAttachment,
the [controller](../../src/kube/controllers/csi.rs) relies on the protected
Pod to prevent premature reclaim. Releasing the Pod first requires a
durable hold on the PV and claim across restarts until the node confirms
unstage or transfers responsibility to the next consumer.

Two [local regression tests](../../src/kube/agent/csi/block_tests.rs)
exercise both errors. Before `f0ad4eca`, a failed unstage left a second,
unrelated volume published. Cleanup now releases that volume and retains
the failed stage for retry after restart. The control in `4fab15c0`
shows that if a second consumer reaches the node, it stages the same
volume again. Replaying the first consumer's journal leaves this stage
alone until the second consumer releases it. All 34 node CSI tests
passed locally. Neither control verifies API deletion or a live mount.

### Local volume subPath containment (B18)

All 23 previously open B18 local volume `subPath` containment cases
passed on Fedora x86_64 against a fresh bundled release build from
`300eaf6d` (tree `923d50dd002e055db44e91a75689f8caefa12f95`,
`rust:1.100.1-alpine`, locked, PGO, separate shim). No runtime code
changes were needed. Three disposable Spec 12 bundled KVM nodes (`lk1`,
`lk2`, `lk3`, Ubuntu 24.04.5 LTS, `v1.37.3+litek8s`, `crun://1.14.1`,
`bundled-wireguard`, 1 vCPU, 512 MiB RAM, 8 GiB OS and 8 GiB data disk
each) ran the pinned Kubernetes v1.37.3 suite with `--nodes 1 --no-serial`.

| Run | Profile | IDs | Result (`DryRun=false`) | Seed | Duration |
| --- | --- | --- | --- | ---: | --- |
| `b18-run1` | B18 | `2068–2071` (`blockfs`), `2106–2109` (`dir-bindmounted`), `2143–2146` (`dir-link-bindmounted`), `2180–2183` (`dir-link`), `2217, 2219, 2220` (`dir`), `2292–2295` (`tmpfs`) + control `2224` | 24/24 passed (0 failed, 0 skipped, 0 missing; parallel exit 0) | 137018 | 149.9s (165s total) |
| `b18-controls` | B18 controls | `2075`, `2113`, `2150`, `2187`, `2224`, `2299` (positive `subPath should support existing directory` across all 6 backings) | 6/6 passed (0 failed, 0 skipped, 0 missing; parallel exit 0) | 137019 | 40s |

Passing all six positive `subPath` directory controls on the same
cluster rules out the earlier `e6a3b3da` blanket `subPath` rejection
caveat for every local backing type. Post-run checks confirmed zero
leftover PVs, PVCs, Pods, namespaces, loop devices (`losetup -a`), or
local-volume mounts on `lk1`–`lk3`. All disposable guests, SSH tunnels,
and `lanhub` were torn down cleanly. Credit all 23 B18 IDs to
`300eaf6d` in [case history](../../compat/nonconformance-history-v1.37.3.csv).

| Artifact | SHA-256 |
| --- | --- |
| Server (`litek8s`, `300eaf6d`) | `f1e2eb11f87c79c7936c58fe532fd84c7ee96bd8e681067fb6c524d5f5cf5fbc` |
| Shim (`litek8s-shim`, `300eaf6d`) | `8aa9da13c107ef8e30a1ebe28c642b57a2664994abff4eac52e3a41f3cf58b97` |
| Evidence archive (`target/spec13a/b18-300eaf6d/b18-evidence-300eaf6d.tar.gz`; Fedora `/var/tmp/lk-b18.E2AQz3/b18-evidence-300eaf6d.tar.gz`) | `c5ac4558ae7593acc1b2f67648609e177fa0f5eb7a6bf60eb9d38426ba6cdb17` |

### CSI expansion without a resizer

Case 1185 has 44 archived CI passes. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L112-L161)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L117-L166)
request 6Gi after the consumer starts. The [mock options](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L211-L214)
omit the [resizer manifest](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L583-L585).
The catalog setup in `1c3a309a` keeps the provisioner and StorageClass
expansion enabled and removes the resizer from this control only.

The assertion checks `PersistentVolumeClaimResizing`, but the
[API value](https://github.com/kubernetes/kubernetes/blob/v1.37.3/staging/src/k8s.io/api/core/v1/types.go#L660)
is `Resizing`. Require full watches of the bound PV and PVC for two
minutes after the request, unchanged capacity, no resize condition
and no expansion RPC. The offline selection matched one test.

On Fedora, 1185 passed on `cedd528a` with the `4d7777ef` mount helper,
seed 137003 and one worker. The provisioner and attacher were present.
Mount identities matched and the Pod reached Running before the request
grew from 1Gi to 6Gi. Both capacities stayed at 1Gi for 121 seconds
across 58 independent samples with no resize conditions or expansion RPCs.
Complete watches agreed on 11 PV, 13 PVC and 5 attachment events.

The [mock](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/controller.go#L583-L590)
advertised `EXPAND_VOLUME`. This pass covers the absence of the resizer.
The local control in `150f3cc8` checks both capacities and the wire
conditions after two reconciliation cycles. All 43 CSI controller tests
passed.

Driver, Ginkgo, live checker and strict JUnit exited 0. Unpublish,
unstage, detach and deletion were verified. The policy, guests, disks
and 11 ports were released. Fedora
`/var/tmp/lk-noexpand.4nnPm7lM/CONTENTS.sha256` covers 334 entries.
SHA-256 `4ac99e577095b26792a90ca38c764b0d8516078d3e0eef925ee0bb01525d4376`.

### P0 disk and restart requirements

The [blank disk cases](#device-and-local-volume-prerequisites) 2609–2615
need native filesystem preparation. In `89065557` the setup filter
distinguishes these seven failures from directory and preformatted
backings. The historical bundled profile stays unchanged.

The [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/utils/utils.go#L241-L310)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/utils.go#L242-L311)
helpers inspect per-Pod device links before stopping the worker. Cases
1253 and 1254 have 22 archived CI passes each. The integrated node
publishes under the plugin directory without those links. Recovery of
the device pins passed [separate controls](#h03-restart-controls).
The setup filter in `9dc5158f` distinguishes those requirements from
readback, subPath removal and SELinux checks on restart.

Case 467 also has 22 archived CI passes. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/service.go#L1204-L1242)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1240-L1278)
require permission to delete API server Pods. The [local regression](../../src/kube/server.rs)
in `94b58a0a` reopens persistent storage, verifies rejection of a duplicate
ClusterIP, allocates a second address and checks both UIDs and addresses
after another restart. Ten focused Rust controls passed. These controls
and setup corrections add no upstream passes.

### CSI controller expansion without restarting the Pod

Case 1184 has 44 archived CI passes. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L90-L179)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L95-L184)
enable resizing and leave node expansion off. The Fedora run used
`cedd528a`, the `4d7777ef` mount helper, seed 137003 and one worker.
The provisioner, attacher and external resizer v2.2.0 were present.

The request grew from 1Gi to 6Gi at resource version 330. The PVC
reported `Resizing` at 331. The PV reached 6Gi at 334 and the PVC at
335. One ControllerExpandVolume returned 6,442,450,944 bytes with
`node_expansion_required=false`. No NodeExpandVolume call followed.
The Pod UID, container ID and mount identity stayed stable. This checks
CSI capacity reporting with the mock. It does not measure physical
filesystem growth.

Driver, Ginkgo, live checker and strict JUnit exited 0. Unpublish,
unstage, detach and deletion succeeded. The policy, guests and 11 ports
were released. Fedora `/var/tmp/lk-expand.5adW26re/CONTENTS.sha256`
covers 332 entries. SHA-256
`7a629c303d74ab3e0de666090fec716894428775738584080bbcfbe2abca01a1`.

### P0 checks that depend on upstream components

The setup filter in `39a3c799` now names the missing component for each
case. In addition to the Pod-managed API server for 467, case 429
(46 archived CI passes) checks kube-proxy routing and the kubelet's
`KUBE-IPTABLES-HINT` chain in [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/networking.go#L548-L625)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/networking.go#L548-L624).
The bundled proxy owns different chains. Case 559 (44 archived CI
passes) requires a separate kubelet for the final mount namespace
checks. The [inline lookup](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/node/mount_propagation.go#L191-L199)
moved to a [helper](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L793-L805)
that still runs `pidof kubelet`. The three cases retain their prior results.

### CSI node expansion and Pod replacement

Cases 1182 (attach off) and 1183 (attach on) each have 44 archived CI
passes. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L96-L199)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L101-L204)
create a second Pod on the same claim and check capacity without
waiting for that Pod to run. The [wait helper](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L556-L580)
accepts either a pending filesystem resize or no resize condition.

The [local control](../../src/kube/agent/csi/expansion.rs) in `d7956c18`
replaces the writer during a resize, keeping its name and changing its
UID. A late completion from the old UID leaves capacity unchanged. The
replacement resumes the plan and confirms the new size. All 35 CSI
agent tests passed. This control earns no upstream credit.

Both cases passed independently on fresh Fedora fixtures with
`cedd528a` and mount helper `4d7777ef`. In each run the controller
returned `node_expansion_required=true`. NodeExpandVolume succeeded,
the PV and PVC grew from 1Gi to 6Gi and resize conditions cleared
before deletion of the original Pod. The request trace ended at 256
bytes. The live journal and filesystem confirmed the full staging
path and mount identity.

| Case | Attachment | Replacement on the same PVC |
| --- | --- | --- |
| 1183 | Attached and detached | New UID, unscheduled, deleted Pending |
| 1182 | `attachRequired=false`, no attachment RPCs | New UID, scheduled on `lk2`, deleted Pending |

Count both as online expansion with the mock driver. Neither run
demonstrated a published volume or a running container on the second
Pod, or physical filesystem growth. Driver, Ginkgo, live checker and
strict JUnit exited 0 for both. Both fixtures drained and released
their policies, guests, disks and ports. Fedora manifest SHA-256 values
are recorded below.

- 1183 `/var/tmp/lk-nodeexpand.cbvWdolO/CONTENTS.sha256`
  `3100a2e23d20e8bd5de3b3693245d5ea8add088ef97518b269628cf200701a4e`
- 1182 `/var/tmp/lk-nodeexpand-off.jNaJ7fKx/CONTENTS.sha256`
  `71b9eb3f30dcfaa13e3f5b0c69cb095823f48be16696e8aeccbcb13c4e1e5938`

### Projected credentials and file ownership

Cases 172, 179 and 189 exercise the same alpha gate as 12 storage
cases covering direct and projected ConfigMaps, Secrets and downward
API files. All 159 CI reports show unspecified outcomes for each. The gate was
absent in v1.33.13 and [defaults off in v1.37](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L1366-L1368).
The [API server](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/api/pod/util.go#L1657-L1703)
drops the overrides on new Pods with the gate off. The [worker](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/projected/projected.go#L472-L486)
must also support item `user` taking precedence over `defaultUser`.
The setup filter in `9fc6a068` distinguishes these from case 178.

This audit exposed a separate issue with ordinary Pod ownership.
For a single effective UID the [native writer](../../src/kube/agent/volumes.rs)
published the private credential bundle as 0644 instead of 0600.
In `c43045b0` crun and containerd use the same ownership rules for
tokens, PodCertificate files and ClusterTrustBundles, including 0640
with fsGroup. An in-process agent with a recording runtime checked
five files on publication and after trust rotation. All 33 focused
Rust tests passed. This leaves all 15 opt-in cases uncredited.

### CSI staging path during node expansion

Case 1186 has 44 archived CI passes. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L659-L668)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L938-L951)
reject an empty staging path. The [current test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L185-L204)
requests deletion without waiting for the first Pod to terminate.

On Fedora with `cedd528a`, helper `4d7777ef`, seed 137003 and one worker,
both Pod UIDs reached Running on `lk2` with the same PVC, device and
inode. Controller expansion required node expansion, which succeeded
1.948 seconds before the first deletion event. The PV reached 6Gi at
resource version 339 and the PVC reached 6Gi with clear conditions at
344. The trace captured 103 of 160 staging path bytes in NodeExpandVolume.
The complete path matched the journal, filesystem and stage, publish
and unstage calls. Both mounts were published and released.

Driver, Ginkgo, live checker and strict JUnit exited 0. Detach, deletion,
policy removal and release of the guests and all 11 ports were verified.
Fedora `/var/tmp/lk-stagepath.esI7lW9H/CONTENTS.sha256` covers 336 entries.
SHA-256 `c52f3f247dc906e2a692b9fd1eef02258db829126b533ff824112e0448e671e6`.

### PVC quota during resize recovery

Cases 1191–1195 each have 44 archived CI passes. The [v1.33.13 matrix](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L410-L454)
already injected final and infeasible errors on the controller or node.
The [v1.37.3 matrix](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L431-L590)
also checks the final quota for successful recovery. It does not test
admission while a larger allocation is outstanding. The [upstream evaluator](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/quota/v1/evaluator/core/persistent_volume_claims.go#L218-L247)
charges whole bytes for the larger of the request and the allocation.

Three independent [quota regressions](../../src/kube/quota.rs) reproduced
gaps in the local API. These controls earn no upstream credit.

- `4970f235` keeps 9Gi charged after a request falls to 5Gi while
  the driver still reserves 9Gi. A second claim must wait for space.
- `479b6ced` checks positive usage changes after admission. A dry-run
  patch that took two claims over 6Gi previously returned HTTP 200.
  Live patches, allocation changes and moves into a full class now
  reject the increase. Recovery and unchanged counts still work.
- `d9d21f55` charges 2 bytes per 1001m request and compares large
  storage limits without floating-point rounding. All 23 quota tests
  passed, including a limit of 9,007,199,254,740,993 bytes.

On a fresh Fedora crun fixture at `cedd528a` with helper `4d7777ef`,
seed 137003 and one worker per selection, all three consumers reached
Running. Device and inode matched across source, Pod and container.
The driver, Ginkgo, live checker and strict JUnit agreed on each result.

- **1191 failed.** The first PermissionDenied preceded the change from
  9Gi to 5Gi by 1.865 seconds. All 14 node calls requested 9Gi. With no
  controller expansion, the PV and allocation stayed at 9Gi, the PVC
  at 1Gi and the status at NodeResizeInProgress until the [timeout](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L845-L856).
- **1192 passed.** After four InvalidArgument responses at 9Gi the node
  succeeded at 5Gi without controller expansion. PV, PVC and allocation
  converged at 5Gi and the resize conditions cleared.
- **1193 passed.** Five controller calls succeeded at 9Gi. Four node
  calls returned InvalidArgument. A 5Gi request could not undo controller
  expansion. The PV and allocation held at 9Gi, PVC capacity at 1Gi and
  NodeResizeError persisted through deletion. This case creates no quota.

The watches caught premature quota release in both node-only cases.
In 1191 usage fell to 5Gi at resource version 353 with 9Gi still allocated.
In 1192 usage fell at 1037 before the allocation changed at 1040. These
runs predate the three quota fixes. Teardown released the mounts,
policies, sockets, guests, disks, processes and all 11 ports.
Fedora `/var/tmp/lk-recovery.bqx1Y8OL/CONTENTS.sha256` covers 658 files.
SHA-256 `ccb8b0eb2c86a99bfe61416a85e092543e26ecb5f08a229517bd1e5d96fdb8b8`.

### Raw block expansion and StorageClass policy

Cases 1250–1252 and 1362 each have 44 historical CI passes. Both
[v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/testsuites/volume_expand.go#L156-L261)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L164-L349)
cover offline and online growth. The newer matrix adds same-node
recreation after controller resize (1251). Both [older](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/testsuites/ephemeral.go#L225-L260)
and [current](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L226-L277)
generic ephemeral tests also resize a Pod-owned claim (1362).
All four require raw block support. The [node call](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/expander.go#L104-L116)
uses the device path. The current worker requires a mounted filesystem.
Keep these cases out of the regression set until a driver demonstrates
actual device growth and preserved data. The setup filter in `1ac1f30c`
now records that requirement and the resizer for generic ephemeral claims.

The negative controls 1275 and 1320 only check for Forbidden after the
consumer runs with expansion disabled. A local API test exposed a
misleading response for block mode. In `2003da1e` both modes now report
the [class policy](https://github.com/kubernetes/kubernetes/blob/v1.37.3/plugin/pkg/admission/storage/persistentvolume/resize/admission.go#L95-L126)
first. With expansion enabled the filesystem request succeeds and block
growth remains forbidden. All 145 focused Rust tests passed. Recheck
the error reason for both historical candidates in the final sweep.
This audit adds no live passes.

### Confirmed exclusions for disabled tests and removed APIs

- **9 and 10.** Both versions skip the load tests for flakiness before
  exercising fairness or priority. See `test/e2e/apimachinery/flowcontrol.go`
  at lines 107 and 192 in v1.33.13 and 109 and 194 in v1.37.3.
- **401 and 411.** Both versions skip node-originated SCTP before the
  first request because DialFromNode lacks support (issue 96482).
  Kernel support cannot change this. The Pod-originated checks are separate.
- **2743.** In v1.33.13 the Windows reboot test selected a node.
  In v1.37.3 `test/e2e/windows/reboot_node.go:56` unconditionally skips
  before selection, even on Windows.
- **175 and 176.** Both versions retain the discovery skips in
  `test/e2e/auth/selfsubjectreviews.go:73,90,106`. Both API modules
  place removal of v1alpha1 in 1.32 and v1beta1 in 1.33. Keep the v1
  resource served by the [registry](../../src/kube/registry.rs).

The CI archive records 44 reasoned skips each for 9, 10, 175 and 176.
All 159 entries for each of 401, 411 and 2743 are unspecified. The
unconditional skips in the pinned source establish those exclusions.
These seven source checks add no live results.

### Confirmed storage pattern exclusions

All 163 pattern checks in the confirmation queue have an upstream
guard that excludes the exact driver and test combination. The
[scope entries](../../compat/nonconformance-scope-v1.37.3.csv) list
each guard and reopening condition. The five active attachment naming
cases use a different part of the same category and remain open for review.

- **27 CSI hostpath.** Compared driver capabilities, volume mode,
  snapshot type, binding and volume source against the test bodies.
  Snapshot support alone cannot supply a missing SnapshotType in 1344.
- **14 iSCSI and 66 local.** The suite excludes pre-provisioned pairs,
  repeats mixed modes only for block patterns, or requires unsupported
  sharing, cloning or snapshots. The local block fsGroup guard in
  2597–2599 runs after setup. A setup failure does not reach the assertion.
- **28 NFS.** v1.33.13 registered one in-tree NFS driver. v1.37.3 splits
  v3 and v4.0. Neither declares snapshot, clone or online expansion.
  The arbitrary data source check requires CSI, and the multiple
  ephemeral volume check excludes immediate binding.
- **12 inline.** Six read-only source requests return nil. Four
  reconstruction tests exclude hostPath by name. The newer network
  disruption checks 1897 and 1918 also exclude both hostPath variants.
- **16 provider combinations.** v1.33.13 used runtime provider and SSH
  checks. In v1.37.3 the framework enforces every provider label.
  Neither OpenStack nor vSphere intersects the disruptive suite's list.

The source audit compared both pins and checked all 163 IDs against
v1.37.3. Of these, 102 have archived skips with reasons and 61 have
only unspecified entries. No live pass or new skip is inferred.

### Confirmed legacy exclusions

All eight tests exist in v1.33.13 and v1.37.3. Several still pass on
upstream clusters. These decisions reflect the required implementation.

- **243** lists ComponentStatus and fetches each name. The API has
  been deprecated since 1.19. The integrated control plane lacks the
  separate scheduler and controller-manager listeners used by the
  upstream probes. The archive has 44 passes.
- **1546** exercises GitRepo wrapper mounts. The gate defaulted off in
  1.33 and was locked off in 1.36. An init container exercises a
  different volume lifecycle.
- **1550, 1551, 2700–2702** require FlexVolume executables for mount,
  attach, detach or resize. The native worker rejects this deprecated
  source. Case 1551 has 24 archived passes and 20 reasoned skips.
- **2573** has 44 archived passes. The test writes a marker, deletes
  the claim, waits for the same in-tree NFS PV to become Available,
  binds a second claim and checks that the directory is empty. Neither
  the NFS plugin nor the deprecated Recycle controller is present.

The [worker control](../../src/kube/agent/volumes.rs)
`unsupported_volume_sources_never_substitute_scratch_storage` passed
for NFS and FlexVolume. It does not exercise the upstream assertions.
All 178 exclusions in the confirmation queue have now been checked.
An empty `--revisit confirm` selection exits nonzero as designed.

### CSI resize recovery after a final error

Kubernetes [distinguishes final CSI errors](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_client.go#L899-L920)
from uncertain outcomes. After a [request change](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/util/operationexecutor/node_expander.go#L90-L98)
another [final failure](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/util/operationexecutor/node_expander.go#L182-L199)
can hand recovery back to the resizer. The 1191 regression failed locally
before `b9ab2673`. The [worker and API](../../src/kube/agent/csi/expansion.rs)
now record NodeResizeError on a final failure. With a changed request
and a repeated final failure, NodeResizeInfeasible lets the external
resizer reconsider the allocation. The worker never lowers it directly.
Uncertain outcomes still retry. Upgrade the server before the worker
to handle the new report. All 36 CSI agent tests passed.

On Fedora the patched `cedd528a` build matched the native source tree
of `b9ab2673` (`6b7612e0df59d3ff4d2febbcb524e494ba3d8fb7`).
The crun fixture used helper `4d7777ef`, the unmodified v1.37.3 suite,
seed 137003 and one worker. The first failure in each case preceded the
smaller request by at least 1.89 seconds.

- **1191 passed.** Two node calls returned PermissionDenied at 9Gi.
  The second triggered NodeResizeInfeasible. Node expansion succeeded
  at 5Gi without a controller expansion call.
- **1194 passed.** Five controller calls returned PermissionDenied at
  11Gi with ControllerResizeInProgress. Controller and node then
  expanded to 4Gi.
- **1195 passed.** Two controller calls returned InvalidArgument at
  11Gi with ControllerResizeInfeasible. Both stages succeeded at 4Gi.

Quota held until allocation changed. Each row shows the resource
versions in the watches. The final charge covered one claim. PV and
PVC capacities matched the allocation and resize conditions cleared.

| ID | Smaller request | New allocation | Reduced quota | Final size |
| --- | ---: | ---: | ---: | ---: |
| 1191 | 354 | 358 | 359 | 5Gi |
| 1194 | 768 | 771 | 772 | 4Gi |
| 1195 | 1170 | 1171 | 1172 | 4Gi |

All three consumers ran on lk1. Source, publication and container agreed
on device and inode. Driver, Ginkgo, live checker and strict JUnit exited
0 for each ID. Unpublish, unstage, detach, fixture cleanup and release
of all 11 ports were verified. No guest OOM events occurred.
Fedora `/var/tmp/lk-final.b7IZ5TDY/CONTENTS.sha256` covers 659 files.
SHA-256 `5cf84e73d15512e18172bc84bd28b2753afeed5c326049f203844ed9b0a3e76a`.

### Reopened checks tied to upstream object names and components

The second review confirms 31 exclusions, including six P0 failures.
Their original results, source locations and conditions for reopening
remain in the [case review](../../compat/nonconformance_review.py).
These decisions add no live passes.

| IDs | Comparison of Kubernetes v1.33.13 and v1.37.3 | Why the original assertion cannot run here |
| --- | --- | --- |
| 1176, 1178–1181 | Both [older](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_attach_volume.go#L93) and [pinned](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L92) tests derive the attachment name from handle, driver and node. The later suite adds the 1181 policy toggle. | Reusing a name lets a late versionless status patch affect a replacement. All five lookups failed on litek8s. The local policy transition and stale patch tests passed on `e8f95aca`. |
| 429, 559 | Both versions require [kubelet-specific checks](#p0-checks-that-depend-on-upstream-components). | External kube-proxy cannot supply the kubelet hint chain. The real agent namespace passed the separate mount control, but the upstream lookup requires a kubelet PID. |
| 100, 467, 2679 | Both suites target a kubelet process over SSH, deletable kube-apiserver Pods or [kind static manifests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/static_pods.go#L115-L139), respectively. | Restarting the integrated agent or server would exercise a different lifecycle. |
| 553, 1078–1081, 1083 | The [user namespace test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet_in_userns.go#L45-L54) is absent from v1.33.13. Both versions query [kubelet unit logs](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L493-L569). | The agent has no kubelet PID or kubelet journal. Matching two empty filtered results would give no evidence. |
| 294, 296, 2681–2683, 2687–2689, 2693–2699 | Both versions discover [control plane Pods](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/metrics/metrics_grabber.go#L102-L142). The [storage assertions](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_metrics.go#L386-L558) read the controller manager. | The scheduler and volume controllers run in the server. A separate HPA controller cannot supply metrics for their work. |

The CI archive has 46 passes for 429, 23 each for 1176 and 1181,
and 22 each for 100 and 467. Cases 553, 1078–1081, 1083, 2679, 2694
and 2699 have only unspecified entries. The other 17 cases have 44
passes each. The exclusions follow from the prerequisites above.

### Provider and hardware requirements

The second review confirmed 472 fixture exclusions, including 272 P0
cases. Each ID retains a reason, source and reopening condition in the
[decision register](../../compat/nonconformance-scope-v1.37.3.csv).
The original outcomes were 458 incompatible and 14 skipped. No new live
run was credited. External cloud accounts are outside the local test plan.

For 434 IDs, the intersection of all provider lists excludes local.
Kubernetes v1.33.13 checked providers at runtime. In v1.37.3 the
[framework](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/ginkgowrapper.go#L353-L364)
enforces each list. This matters for 98, 101 and 568, where the SSH
list includes local and a second check excludes it.

| Cases | Required evidence and historical coverage |
| --- | --- |
| 119 Azure Disk, 61 Azure File, 100 vSphere | Both [older](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/drivers/in_tree.go#L965) and [pinned](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L970) drivers select in-tree provisioners. Reopen with provider-specific CSI migration and working storage. The Hetzner mock supplies neither. Respectively 101, 52 and 88 IDs have archived skips with reasons. |
| 138 GCE persistent disks | Both pins use [the PD CSI driver](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L981-L1016). Reopen with observable PD operations. 84 IDs have 22 CI passes each, 24 have reasoned skips and 30 have no specific outcome. |
| 38 GCE local SSD | Both pins select a mounted SCSI filesystem SSD under [the GCE device directory](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L278-L281). A directory on the guest disk cannot verify this hardware. 34 IDs have 22 reasoned skips each and four have no specific outcome. |
| 16 other provider checks | 37, 38, 87, 98 and 101 need control plane operations. 104, 140, 142, 316, 568 and 1071 require provider-specific networking, registry or node setup. 1065–1067 need NVIDIA hardware, 1535 needs EBS rejection and 2703 needs PD shutdown recovery. Thirteen have upstream passes. |

The [local migration check](#cinder-migration-precondition) covers the 93 OpenStack and Cinder cases.

### Optional features and default controls

The second review confirmed 89 exclusions across 15 gates. Each test
needs the enabled behavior and lacks a corresponding litek8s implementation.
The [v1.37.3 defaults](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go)
disable all 15. Only coordinated election, split Pod logs and CSI health
also appear in the [v1.33.13 gate table](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/features/kube_features.go).
All 159 reports have unspecified outcomes for each ID. The decision
rests on source requirements. No live outcome changed.

| IDs | Required implementation |
| --- | --- |
| 172, 179, 189, 1521–1522, 1528–1529, 2662–2663, 2667–2668, 2672–2673, 2677–2678 | [Atomic file ownership overrides](#projected-credentials-and-file-ownership), including per-item precedence. Ordinary Pod ownership remains covered separately. |
| 21–26, 125–126, 132, 996–998, 1009–1010, 1085–1086, 1104–1108 | LeaseCandidate election or Workload and PodGroup APIs with controller and scheduler behavior. The [registry](../../src/kube/registry.rs) serves Lease and PriorityClass. |
| 513–530, 934, 936–937, 955–963, 984–986, 999–1000, 1002–1003 | Device accounting against allocatable resources, pool status requests, compatibility groups or optional node operations. The [allocator](../../src/kube/controllers/dra.rs) filters unsupported mappings, counters and skip requests. Keep the unset control 1001 separate. |
| 165–167, 715, 806–808, 1537–1538 | StatefulSet Recreate, preemption during resize, resizing memory-backed volumes or explicit emptyDir modes. A rolling replacement or [container-only resize](../../src/kube/resize.rs) does not perform these operations. |
| 703–704, 850, 1084 | An allocated-Pod view, an [HTTP/2 cleartext probe](../../src/kube/agent/probe.rs) or independent container log streams. |
| 1109–1111 | CSI backend and volume health calls with status transitions. Case 1112 separately requires a statistics call with volume health disabled. |

Reopen each group when both the API and its consumers support the
option. Keep the default controls on the original configuration.

### CSI unstage recovery

E75 repeated [1215 after the deletion timeout](#csi-cleanup-after-a-failed-unstage)
and ran 1216 for the first time with the mount helper. Both
[v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
need the replacement to run before unstage can succeed. Each has 23
archived CI passes. On `cedd528a`, waiting for unstage kept the first
Pod alive for the full 300 seconds in 1215.

On Fedora, `e8f95aca` transferred pending cleanup to the PV after
unpublish. In each case unstage failed twice. The claim was protected
when the first Pod disappeared. Two distinct Pod UIDs reached Running
on lk1 with matching backing, publish and container mount identities.
The second Pod staged the same volume again. Its unpublish and unstage
succeeded. Neither case made controller attachment calls.

| ID | Error | Backing device and inode | Resource versions in order, PV hold → first Pod deletion → publication cleared → PVC deletion |
| --- | --- | --- | --- |
| 1215 | InvalidArgument | `64769:262225` | 292 → 293 → 319 → 321 |
| 1216 | DeadlineExceeded | `64769:262226` | 607 → 608 → 633 → 635 |

The deletion events retained old finalizer lists. Verify release by
publication clearance, actual deletion and empty inventories. Upgrade
controllers before agents and clear holds before rollback. An older
controller can miss a pending hold. A lost worker can delay claim release.

Both extended runs used the musl PGO build with a separate shim, helper
`4d7777ef`, unmodified v1.37.3, seed 137003 and one worker. Driver,
Ginkgo, live checks and strict JUnit all exited 0. The policy, binding,
mounts, sockets, guests and disks were removed. The private manifest
`/var/tmp/lk-unstage.TB3oACve/CONTENTS.sha256` covers 504 files.
Its SHA-256 is `b94264a14f372ae3c3966eff7530d7f6de28ba3190bb81181afe9d5112614698`.

### Cinder migration precondition

The 89 [Cinder driver cases](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L765-L820)
and both OpenStack parameter sets in [1534](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L183-L211)
use `kubernetes.io/cinder`. Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/persistentvolume/pv_controller.go#L1815-L1832)
translate that name before notifying the provisioner. Of the 89,
79 have archived CI skips with reasons and ten have unspecified results.
For 1534 the old local pass ran no matching parameters. All 159 CI
reports are unspecified.

A disposable API server on `23086f62` with CSI enabled, no nodes and
no provisioner received two Immediate classes and 1 GiB filesystem
claims. Both claims stayed Pending as expected. The [controller](../../src/kube/controllers/csi.rs)
copied the provisioner from each class verbatim to both stable
and beta annotations. The in-tree claim kept `kubernetes.io/cinder`.
Only the native control advertised `cinder.csi.openstack.org`. Neither
claim carried a migration annotation.

Confirm these 90 fixture exclusions. A DevStack backend alone cannot
supply the missing translation. Before running these cases on OpenStack,
verify migration, then attachment, data across reattachment and reclaim.
Keep 1530–1532 active. Their provider guard still applies but the default
class can use native CSI. No upstream pass was added.

### Windows worker requirements

The [worker](../../src/kube/agent/mod.rs) in `23086f62` registers Linux.
In `node_admission_rejects_a_preassigned_pod_for_another_os`, a Linux
Pod ran and a Windows Pod failed with PodOSNotSupported before sandbox
creation. The [WSL 2 smoke test](../platforms.md) used Linux containers.
Native containerd and HNS support in `65fd08b5` and `1e352f04` on
`feat/native-platforms` is absent here.

Confirm 41 fixture exclusions for this revision. Both Kubernetes pins
require a [Windows node for event logs](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L580-L623)
in 1075, 1076 and 1082. Cases 2705–2742 have [Windows guards](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/framework.go#L31-L45),
including the Linux client in [2707](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/hybrid_network.go#L43-L85).
The corresponding files in v1.33.13 have the guard too, except for the
[new subPath cleanup case 2740](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/subpath_cleanup.go#L40-L44).
Of these 41 cases, 25 have nine archived CI passes each, three have only
reasoned skips and unspecified outcomes, and 13 have no specific outcome.

Reopen on a build with a verified native Windows Pod, CRI and networking.
Check each case's additional prerequisites in the decision register,
including event logs, HostProcess, DirectX and domain membership where
required. No Windows execution or upstream pass was credited here.

### Local device controls after prebinding support

On `23086f62`, an isolated API with no worker received three PVCs,
each followed by a matching static local PV with hostname affinity.
A Filesystem request bound automatically. A Block request naming its PV
also bound. The unnamed Block request stayed Pending. Five focused
tests verified affinity, UID, backing validation, prebinding and denial
of device use before path setup. No disk was opened or formatted.

Confirm 45 exclusions for the current [static local implementation](../../src/kube/controllers/local_volume.rs).
All have archived passes, 22 cases in 44 runs each, 16 in 23 and seven
in 22. The [seven failures in 2609–2615](#device-and-local-volume-prerequisites)
retain their original outcomes. The other 38 were incompatible.

| Cases | Required behavior and decision |
| --- | --- |
| 2025, 2026 | Both [older](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/framework/volume_resource.go) and [pinned](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/framework/volume_resource.go#L266-L287) helpers omit the volume name and call [CreatePVCPV](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/pv/pv.go#L346-L376) with prebinding disabled. They need automatic Block binding before the mismatch or unused-device assertion. Retain Filesystem controls 2064 and 2065 and explicit binding control 2066. |
| 2013–2015, 2020, 2022, 2027, 2595–2596, 2600–2601 | Require actual raw device publication and cleanup. Granting a binding cannot provide I/O. Reserve automatic selection for devices that workers can publish. |
| 32 blank filesystem cases, including 2609–2615 | Both pins [supply a loop device](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L147-L157). The [worker](../../src/kube/agent/volumes.rs) requires an existing directory for local filesystems. Reopen with verified device identity, exclusive ownership, blank-media detection and remount recovery. Preformatting would bypass the first mount. |
| 2585 | Requires [local filesystem growth](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/local_volume_resize.go#L89-L133) on an enlarged device. Require a capacity check after remount before accepting support. |

### Native local media review · 2026-12-30

`32621467` reopened the original 45 H01 cases including 34 P0. The
[review](../../compat/nonconformance_review.py) still has 2,744 unique IDs.
The seven failures at 2609–2615 and 38 incompatible outcomes above remain
historical evidence. No prior pass was recredited. **Upstream v1.37.3
planned 45, attempted 0, passed 0, failed 0, skipped 0, unrun 45.**
The linked Fedora environment was visible but SSH denied access and remote
execution through a delegate was unavailable without approval. No Fedora build,
KVM allocation, upstream seed, JUnit, driver exit status or live checker result.

| Unrun group | IDs |
| --- | --- |
| Raw Block · 12 | 2013–2015, 2020, 2022, 2025–2027, 2595–2596, 2600–2601 |
| Blank Filesystem · 32 | 2028–2049, 2054, 2059, 2061, 2609–2615 |
| Growth · 1 | 2585 |

**Supplemental controls only.** The Mac cross-build ran on Ubuntu arm64
under QEMU HVF with 1 vCPU, 512 MiB, separate 8 GiB system and data images,
and an extra 1 GiB scratch disk. The first disposable OS overlay was
accidentally overwritten by a setup script and discarded. All reported
live controls used a fresh guest, kernel 6.8.0-155, crun 1.14.1, no CSI,
namespace `pv-o7umgtxl`, a private API and two separate 20 MiB scratch loops.
The final running executable matched the staged hash before and after restart.

| SHA-256 | |
| --- | --- |
| Ubuntu Noble arm64 | `988fa609ca9078ab9374d7574adb0c86ff108340a1afd24e1131018dcf9fb6c5` |
| BusyBox 1.37.0 | `049bef498eca568213ceea298e0548f7c0fdf95aa5fd4e5e69688b8fc4b723a4` |
| litek8s · `0a221e5b` | `9ae3f83a1a89ce4ab4e4019eb3e421dd76d655f99eaf1a9c3f76ce64e7da3a66` |
| litek8s-shim | `a27ebb2b12cde9866ff7a82c0cd5b084833e7a9308ba3d9a0f36acb8429f3120` |
| Linux · local-media | `3f6b38c3f5796b3e2b2b0578813914d3a9e5f7a9fb0fc47d389878ca158b7cef` |

- `29e1a314` and `7f153a46` cover immediate and delayed Block binding.
  `2e71e35c` and `a96ca6d1` add [assigned media](../local-volumes.md#dedicated-local-devices-on-linux).
  Raw I/O persisted, two read-only consumers denied writes, mismatched use
  produced FailedMount and an unused device was absent. The blank loop
  became ext4. Directory and preformatted controls ran separately.
- `817e79cd` fixed lost mount flags and a reader joining a writer with
  an active subPath. Two non-root consumers shared group 1234. A later Pod
  verified group 2345. On the final build a bundled process restart
  preserved all three Pod and container identities and data on raw, ext4
  and directory volumes. Deletion during worker downtime is still unverified.
- `888a3288` and `eed14d90` grew the same disk (sequence 24) from 20 to 30
  to 40 MiB. The ext4 UUID stayed fixed, 4 KiB block counts rose from
  5,120 to 7,680 to 10,240 and remount preserved the files. The final Pod
  reported 35,560 KiB. [2585](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/local_volume_resize.go#L55)
  uses an [already-mounted directory](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L176-L189).
  It remains on hold until that mount can be independently authorized
  and its physical size reconciled with the requested capacity.
- The default Mac suite passed 2,063 tests with five existing ignores,
  after limiting resize wakeups fixed a sandbox retry regression. All 102
  Python and 16 selected Linux checks passed, including lock contention,
  partition refusal, cancellation and data preservation. Use
  `bench/fixture-tests.sh local-media` with `LITEK8S_MEDIA_SCRATCH` set to
  a dedicated disposable guest mount. Cleanup confirmed no Pod mounts,
  loop associations or remaining test objects. Removed the guests and disks.
  Private logs and per-ID outcomes are under `target/spec13a/local-pv.O7umGTxl/`.

**Next run.** Verify the Mac source diff and binary on isolated Fedora KVM
guests. Associate each upstream loop with its exact PV UID only after checking
its scratch backing. Use the separate selections in `f3ba91a9`, starting
with 2027, 2025–2026, then 2615 and 2609. Require exact JUnit names,
assertions, driver and checker success, and clean teardown before credit.
Keep disruptive SSH runs and previously credited controls separate.

### Pod budgets on the resize endpoint

The [Pod budget matrix](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_level_resources_resize.go)
is absent from v1.33.13. Its [feature gate](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L1693-L1696)
was alpha in 1.35 and enabled by default in 1.36. Each of the 69
excluded cases has 23 archived upstream passes and a local failure.

On a disposable API server built from `23086f62`, a strategic merge
patch to `pods/resize` changed a container CPU request from 100m to 150m.
The [same endpoint](../../src/kube/resize.rs) rejected both changing an
existing Pod request from 200m to 300m and adding 300m to a Pod without
a budget. Both stored specs were unchanged. This isolates admission
from node behavior. Five resize tests also passed locally.

Confirm these as missing runtime support. The 36 Guaranteed and 28
Burstable matrix cases need separate Pod and container grants, restart
handling and reversal. Cases 694–697 cover equivalent settings and
missing requests or limits. Case 698 needs admission followed by a
node refusal below live memory usage and recovery. Removing the API
guard would allow an unenforced budget. Reopen with parent cgroup
updates, allocation status and recovery after restart. Keep the
[container controls](#container-resize-and-reversal) and 702 separate.

### CSI statistics without volume health

The disabled branch of `test/e2e/storage/csimock/csi_node_volume_health.go`
in [1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_volume_health.go#L70-L132)
and [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_volume_health.go#L80-L132)
still needs a successful statistics request. The 159 archived results
were unspecified. The mount helper resolves the embedded publish barrier.
The agent in `ef51d475` queries published filesystems on capable drivers.

E76 ran only 1112 on three fresh Fedora-hosted guests with the
`4d7777ef` helper, musl PGO, separate shim, crun, seed 137003 and one
worker. The Running consumer on lk2 shared device and inode
`64769:262225` with the backing and publish paths. After 21.8 seconds
one NodeGetVolumeStats returned OK for handle 4 at that Pod's path.
All three traces showed zero NodeGetVolumeHealth calls. Unpublish,
unstage, detach and deletion succeeded. The live check and strict
JUnit passed. Teardown released the policy, mounts, sockets and guests.
Credit only the disabled control. The report SHA-256 is
`9da85b25dda081c17b257dfda4f41dcea8949fa2de6ae025b524b44a3804e4ed`.
The 354-file manifest SHA-256 is
`e22cdb290ff6fc658e941e078c6e5eeaa2cd78ba65544bbf7a3ce6e7c60150e4`.

### Node plugin, user namespace and label requirements

Rechecked 93 exclusions against Kubernetes 1.33.13 and 1.37.3 and
litek8s `23086f62`. All 159 archived outcomes were unspecified for
92 cases. The exception is 1306 with 22 passes and 137 unspecified.
The original failures, skips and interruption remain recorded. No new
upstream passes are claimed.

| IDs | Required behavior and decision |
| --- | --- |
| 549 | Both pins identify this as the [v1.24 external provider test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/image_credential_provider.go#L47-L80). It needs a node exec plugin and a private image pulled with Always. The [agent](../../src/kube/agent/pull_secrets.rs) reads Pod pull secrets. Four local tests passed for that path. Reopen with the plugin and a test registry that exercises it. |
| 910–912, 932 | Both pins require distinct non-host mappings and allocation in subordinate ranges for 911 and 912. Only the newer pin includes these [start counters](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L388) and [Restricted Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L928) variants. The [common runtime](../../src/kube/agent/runtime.rs) rejects `hostUsers=false` before launch. The versioned admission control passed locally. Actual mappings, cleanup and start accounting require node support. |
| 924–926 | Both pins check [emptyDir relabeling](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L224-L321) with ordinary, hostIPC and hostPID Pods. Their final denial check depends on enforcement. Require enforcing workers with observed process and volume labels. |
| 1135–1136, 1138–1149 | Both pins include these [14 mount scenarios](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L55-L410). Even the driver opt-out in 1136 requests a labeled Pod. Reopen with verified labels, recursive relabeling and policy-aware staging. Keep the interrupted 1138 result. The unlabeled 1137 is independent. |
| 1150–1175 | Both pins check [volume manager counters and controller events](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L418-L443). An absent collector cannot prove a zero change. Require real conflict detection, counters and warnings. |
| 1306 | Both pins request the level `s0:c0,c1`. The containerd run reached attachment and failed on [CRI label validation](../../src/kube/agent/cri.rs). Require label propagation through the sandbox, consumer and volume before checking subPath recovery. |
| 44 [restart combinations](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/disruptive.go#L209-L279) | Both pins vary deletion and label reuse. The 1331–1334 controls verified recovery with SELinux inactive. Bundled crun lacks the label path. Reopen with enforcing workers and demonstrated label preservation or transition for each backing type. |

These are missing components or prerequisites. Keep the launch guards.
An OS flag cannot supply label propagation. The remaining P0 failure
under review is 1011. Force deletion still needs an independent device
reservation until node cleanup succeeds.

### Native NFS and iSCSI binding controls

Both [1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/in_tree_volumes.go#L29-L35)
and [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/in_tree_volumes.go#L29-L35)
register these drivers. The latter separates NFS v3 and v4. All 104
NFS cases had 22–44 historical passes each. All 159 reports were
unspecified for each of the 61 iSCSI cases.

On an isolated `23086f62` API server, five 1500Mi claims named matching
static PVs. The hostPath filesystem pair bound. NFS and iSCSI each
stayed Pending in filesystem and Block modes, with Available PVs and
no claim references in two samples. The [local binder](../../src/kube/controllers/local_volume.rs)
accepts local and hostPath sources. Neither network source has a CSI
driver field. Two [worker tests](../../src/kube/agent/volumes.rs)
also verified rejection of unsupported backing and inline sources.
No network device or export was mounted in this control.

- 1533 requires [external provisioning](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L269-L337).
  Supplying the missing provisioner role alone leaves binding and reclaim
  unresolved. A client mount is unnecessary for that case.
- [Static Block negatives and unused volumes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L201-L255)
  require binding before the mount assertion or a Running Pod. The
  [timestamp cases](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/persistent_volumes.go#L255-L297)
  2574 and 2575 also call the writer. Keep the dynamic rejection
  controls 2328 and 2391 and the unclaimed timestamp 2577 credited.
- The 76 subPath cases and the data, sharing and recovery checks need
  actual native mounts. Reopen with client support, verified export or
  device identity, recovery and teardown. A CSI substitution changes
  the source under test. Keep the 165 per-case decisions and original
  failures in the register.

### Raw block expansion and worker mount layout

- **1250–1252 and 1362.** Each has 44 archived passes. Both pins cover
  offline, online and ephemeral growth. The [same-node recreation](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L349-L405)
  in 1251 is new since 1.33.13. The [admission control](../../src/kube/controllers/csi.rs)
  rejected Block growth even after expansion was enabled for the class.
  The filesystem request succeeded. All ten focused binding, resize
  and recovery tests passed on `23086f62`. Keep all four failures.
  Reopen with device-path expansion and independent capacity and data
  checks. Simulated CSI hostpath growth cannot prove a larger device.
- **23 restart cases.** Each has 22 archived passes. Both pins look
  for Pod UID device links (1253–1254) or two types of UID-bearing
  mount before graceful or forced deletion (14 cases). The seven
  [stale bind checks](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L1093-L1155)
  added since 1.33.13 also use crictl. The [block targets](../../src/kube/agent/csi/mod.rs)
  are under plugins. [crun](../../src/kube/agent/crun/subpath.rs)
  stages subpaths under the container bundle. [CRI](../../src/kube/agent/cri.rs)
  passes the prepared source path. Neither offers the required pair
  of host mounts. Four focused tests passed on `f1813c21` for journal
  replay and subpath handling. Keep the [independent recovery evidence](#h03-restart-controls).
  Reopen when the actual device links or binds can be verified before
  disruption and after restart. Synthetic paths would mask leaks.

### Device allocation after the toleration fix

All 25 cases below failed and each had ten historical passes. Compare
[1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/dra/dra.go)
and [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go)
with the [allocator](../../src/kube/controllers/dra.rs) at `f1813c21`.
The 51 focused tests passed, including placement, claim limits,
administrative sharing, reservation recovery and driver negotiation.

| IDs | Missing requirement and retest condition |
| --- | --- |
| 938–940, 942–943, 945–949, 951–954 | The 1.34+ extended resource tests require generated claims, per-container mappings, contention and release. The scheduler consumes explicit claims and templates. Retest with translation and lifecycle accounting. Keep plugin precedence and invalid-name controls separate. |
| 990, 1004 | The later suite tests partial capacity and shared counters. Administrative access leaves ordinary reservations intact. Require quantitative accounting through release before admitting these devices. |
| 991 | Both pins require eviction of an existing consumer and the deletion condition. Placement checks cannot provide eviction. |
| 1005–1008, 1050 | Both pins cover ordered alternatives. Require firstAvailable allocation, constraint evaluation and configuration scoped to the chosen subrequest. |
| 1045 | The 1.36+ health case requires NodeWatchResources and message transitions in allocatedResourcesStatus. The node handles prepare and unprepare only. |
| 1052, 1053 | Both pins exercise the v1beta2 API. The [registry](../../src/kube/registry.rs) offers v1 and v1beta1. Require v1beta2 objects and ordered alternatives for 1052. |

Confirm these limits for the current scheduling profile. Keep 992 and
994 separate. The older suite exercises NoSchedule with Exists. The
newer tests distinguish NoExecute and NoSchedule. Neither tests eviction.
For 1011 retain the active investigation into reservation lifetime.

### API diagnostics, autoscaling and default storage

On an isolated `23086f62` API server, all three verbose health reads
returned `ok`. Discovery lacked internal.apiserver.k8s.io. Metrics
included classic `litek8s_apiserver_request_duration_seconds` buckets.
Six focused controls on `f1813c21` passed for health measurements,
node metrics, autoscaler inputs and default class selection.

| Cases | Evidence and scope |
| --- | --- |
| 79, 86 | Both pins need StorageVersion identity collection and specific control plane health checks respectively. The sample had 24 and 44 passes. Reopen with the internal API and GC for 79 or actual named hooks for 86. |
| 298 | New since 1.33.13 with 44 passes. The [server](../../src/kube/server.rs) always emits text. Require native spans alongside classic buckets in delimited protobuf. |
| 431, 432, 1072 | Both pins request host logs via the node proxy or a runtime runningpods count before and after deletion. Each has 44 passes. The fixed reads offer inventory and metrics. Keep these failures until the requested handlers and access checks exist. |
| 550–552 | Both versions need system container samples even at zero additional Pods. Reopen with actual runtime statistics and capacity for the 100-Pod variants. |
| 190, 223 | New since 1.33.13. The [adapter fixture](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/autoscaling/autoscaling_utils.go#L874) disables TLS verification. Preserve [verified transport](../../src/kube/aggregator.rs) and require a trusted fixture. Case 223 also needs zero as an accepted minimum and recovery from zero. All reports for these two and 550–552 were unspecified. |
| 1530–1532 | Both pins restrict [the enclosing group](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L333-L397) to five providers. The sample recorded 22, 22 and 23 explicit skips respectively. Local default selection assigned only the eligible pending claim. Require an eligible provider and working dynamic class for the upstream tests. |

### Terminated Pod collection at scale

Both pins [create 1,000 Pods and require 100 survivors](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_gc.go#L35-L109).
All 159 historical entries for 831 were unspecified. The run on
`25422ea4` retained all 1,000. For S04 alone, start an empty B-scale
cluster with `SPEC12_BUNDLED_OPTIONS=--terminated-pod-gc-threshold=100`.
Check the server argument and exclude other terminal workloads because
the threshold applies across namespaces.

On `23086f62` two watches agreed on all 3,000 events. The first deletion
came 20.003 s after the first failure. GC removed 900 Pods over 83.770 s.
An independent list at RV 3125 identified the exact 100 Failed Pods later
removed by namespace cleanup. Create and update p95 bounds were 2.5 ms
or less. Server RSS peaked at 54.85 MiB in samples. No guest reported OOM.
Only 831 ran on three fresh Fedora crun guests with seed 137003 and one
worker. The live check, strict JUnit and teardown passed. Report SHA-256
`6476731a1a886b6510514c70f30059ef2bb141c60d8fbae5ee2df4e7f3c11aa8`.

### Network fixture boundaries

Rechecked 13 exclusions against v1.33.13 and v1.37.3. Four focused
controls on `9154b67d` verified Pod DNS selection and external
LoadBalancer status ownership. Retain the original failures and skips.

| Cases | Evidence and conditions for a rerun |
| --- | --- |
| 224, 225 | Both pins need a scalable DNS Deployment. The first replaces and deletes the autoscaler configuration and tests recovery. The second also needs actual cluster growth. The fixed guests have neither autoscaler. All 159 reports were unspecified for each. |
| 312–314 | Each has 22 archived passes. [The client](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/dns_common.go#L73-L129) uses its default resolver for stub domains, PTR and external names. The [built-in server](../../src/kube/dns.rs) ignores the Corefile. A separate DNS Pod alone cannot redirect ClusterFirst. Require a working default DNS add-on, changed answers and restored configuration after restart. |
| 327, 426 | See [the executor audit](#conntrack-observation) and [route check](#network-prerequisites). The first has 44 historical passes but neither guest kernel exposes the required table and the pinned image lacks the tools. The second needs public IPv6 routing, absent on Fedora. All its reports were unspecified. |
| 334, 336, 337, 340 | Only 334 and 340 had archived passes, 23 each. Both versions need a real LoadBalancer provider. Verify UDP across Service type changes or backend replacement for the first three. For 340 verify provider cleanup and finalizer removal. External kube-proxy alone owns neither provider ingress nor cleanup. |
| 433 | 44 historical passes. Even setting diagnostic Ready status left the second range unusable. Require actual ServiceCIDR reconciliation, allocation and traffic through both ranges. |
| 470 | 44 explicit skips. The [capacity-based test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/topology_hints.go#L55) uses Auto and equal-CPU zones. Require an allocator and five consecutive local replies. Explicit trafficDistribution preferences in 471–476 are independent. |

### Unlabeled CSI mount control

Case 1137 passed alone on `23086f62` with the E-mock-hook helper
`4d7777ef`, seed 137003 and one worker. Both pinned versions exercise
[the absence of mount flags](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L283-L316)
without requesting a Pod or container context. All 159 archived
entries were unspecified. Fedora hosted fresh Ubuntu 24.04.5 LTS
guests. The distro flag matched the guests. AppArmor was active and
SELinux was inactive. This result covers only the unlabeled control.

The ReadWriteOncePod volume used a driver with `attachRequired=false`
and `seLinuxMount=true`. Stage and publish requests for handle 4 both
specified ext4 with empty flags and returned OK. On lk2 the Running
container, publication and backing shared device and inode 64769:262225.
No attachment RPC occurred. Unpublish and unstage succeeded after
deletion began. Live checks, strict JUnit and cleanup passed.
Report SHA-256 `9fb7f23efc681c620daf27e40a28895449f9195bb0fc743e2baafd6575606679`.

### Device cleanup under partial failure

The [force-delete case](#device-and-local-volume-prerequisites) 1011
remains failed. A matching old UID in the node journal can delay a
replacement on that node. It cannot protect a device from another
claim scheduled elsewhere. [Pod termination acknowledgements](../../src/kube/server.rs)
also require the old Pod UID to match a live object. The next design
must persist the node, Pod UID, claim UID and exclusive allocations before
deletion, include those allocations in scheduler decisions and replay
cleanup acknowledgements on reconnect. Test restart on both sides of
the acknowledgement with a competing claim. Preserve the finalizer
until this handoff exists.

Two [agent regressions](../../src/kube/agent/dra/mod.rs) reproduced
independent failures during this review.

- `42bd9d11` excludes uncalled drivers from cleanup after an earlier
  prepare fails. The restart test previously failed on an unregistered
  second driver despite only one RPC. Uncertain calls still require cleanup.
- `5dd00d8c` continues cleanup after an unavailable driver. The test
  previously counted zero calls to the next driver. It now verifies a
  failed RPC, durable partial success, removal of a shared reference,
  restart and eventual completion after reconnection.

All 68 targeted Rust checks passed together. These are local controls.
Neither adds an upstream pass. Drain device workloads before downgrade.

### DRA device tolerations

The [earlier suite](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/dra/dra.go#L1371-L1386)
covered NoSchedule. In v1.37.3 both [NoSchedule](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L2888)
and [NoExecute](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3069)
exercise keyless Exists tolerations. Each case had 10 archived passes.
The allocator previously rejected the requests. On `f1813c21` the
two cases passed together on three fresh Fedora KVM guests with
E-DRA-CRI, containerd and CDI, seed 137003 and one worker.

For each case all ten devices carried the expected effect. The
template, generated claim and allocation retained the toleration.
Case 992 used device-0 on lk3 and 994 used device-0 on lk1. Each
Ready container had the claim-specific CDI marker and `user_a=b`.
After unprepare, the journals, CDI directories, driver sockets and API
objects cleared. The live checker, strict JUnit and teardown passed.
This covers initial placement. Eviction in 991 remains excluded.
The run predates the [cleanup changes](#device-cleanup-under-partial-failure).
Report SHA-256 `6de5f463db85ea28077d6b3b897e6a4bde442e6eb837a23ce00d31af28654b4d`.

### Snapshot metrics with guarded reclaim

Cases 1221 and 1222 passed together on `f1813c21` with E-mock-snapshot,
crun, three fresh Fedora KVM guests, seed 137003 and one worker.
All 159 archived entries per case were unspecified. Both pins create
[the source PVC](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
outside [mock cleanup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L242-L253).
Earlier runs on stock Kubernetes and litek8s left two Released PVs.

Use the E27 snapshot APIs and controller v8.2.0. Start the observer before
Ginkgo in an empty disposable cluster. Match the new namespace UID,
driver, `snapshot-test-pvc` UID, bound PV claimRef and handle, class,
snapshot and content UIDs. Require the matching snapshot and content
to be ready, source protection released and no live consumer. Delete
only that PVC with UID and resourceVersion preconditions. Stop on any
mismatch. Never change finalizers, metrics or driver lifetime.

Source deletion followed readiness by 26 and 27 ms. Both DeleteVolume
calls succeeded and both PVs disappeared before teardown. Pre-provisioning
reused the original snapshot handle. Successful CreateSnapshot,
CreateSnapshotAndReady and DeleteSnapshot each increased by one per
driver. Live checks, strict JUnit and inventory drain passed. Use the
1224 class guard if needed. The initial fixture check and group exited
1 for two stale sockets. Guarded removal after ownership and listener
checks restored baseline. The final fixture check, all three unchanged
guest checks and teardown exited 0. Require those checks for credit.
Report SHA-256 `a24abf9e3b19bf7daab47629d4847651cd9c1c5dce4a8f3dec40d8b79c206406`.

### Unassigned external IP with kube-proxy

Case 439 passed alone on `f1813c21` with E-proxy-137. Both pins
[check backend connectivity](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1313)
via DNS, ClusterIP and an unassigned external IP. There were 44
historical passes. Use an isolated network and verify that 203.0.113.250
is unassigned. A skip on admission denial does not qualify.

The initial boot aborted during a fixture helper update before testing.
On fresh Fedora KVM guests, upstream kube-proxy v1.37.3 owned iptables
on all three nodes. Four TCP requests reached the backend. Counters
recorded three ClusterIP packets and one external IP packet. No address
or route was added. The outbound isolation filter counted zero packets.
Ginkgo, live checks, strict JUnit, drain and teardown passed with seed
137003 and one worker. The bundled proxy limitation remains.
Report SHA-256 `b9c9621390d8b87267bf819ede651dc823e033bcc4e7f1480c0a69cd0b1d3a73`.

### Supervised proxy recovery

Case 99 passed alone on `f1813c21` with E-proxy-restart. Both pins use
[the node address fallback](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/node/resource.go#L286)
to reach workers without an ExternalIP. The [restart loop](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/daemon_restart.go#L361)
needs actual targets. There were 22 historical passes. Use provider
local and one independently supervised upstream kube-proxy v1.37.3
per disposable guest. Permit one intentional restart per instance.

Ten pause Pods reached Ready. SSH reached all three guests. After
one SIGTERM each, lk1, lk2 and lk3 changed PID and recovered health
in 1.396, 1.462 and 1.460 seconds respectively. All three resynchronized
and routed TLS Service traffic. Live checks, strict JUnit, drain,
inventory and teardown passed with seed 137003 and one worker.
This result covers the external proxy only.
Report SHA-256 `6db461e793172564bb0b0f5085fbda2b4253667d3dd9f726e561e7b938a73f7e`.

### Traffic distribution with external kube-proxy

Cases 471–476 passed together on `9154b67d` with E-proxy-zones.
Both [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/traffic_distribution.go)
and [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/traffic_distribution.go#L52-L158)
require three zones. Cases 471, 472 and 475 need at least two
schedulable nodes per zone. Each case had 44 explicit historical skips.
The original controller omitted locality hints. The new regression
first observed a missing zone for a ready endpoint. An isolated API
check also confirmed relabeling and preference removal.

Use six schedulable crun nodes on Fedora KVM. Set two nodes per
`topology.kubernetes.io/zone` value before starting upstream kube-proxy
v1.37.3 in external iptables mode. Verify exclusive ownership, zone
synchronization and no restarts on every node. With seed 137003 and
one worker, the endpoint zones and ready-endpoint `forZones` matched.
Only PreferSameNode also requested `forNodes`. Check the actual replies.

| Case | Preference | Clients | Recorded replies |
| --- | --- | ---: | ---: |
| 471 | PreferClose | 4 | 44 |
| 472 | PreferSameZone | 4 | 64 |
| 473 | PreferClose | 3 | 33 |
| 474 | PreferSameZone | 3 | 37 |
| 475 | PreferSameNode with zone fallback | 4 | 44 |
| 476 | PreferSameNode after endpoint loss | 2 | 66 |

For 476 the affected client recorded 11 local replies, 11 fallback
replies and 11 replies from the local replacement. One fallback reply
arrived during proxy convergence after readiness. Live checks, strict
JUnit, inventory drain and teardown passed. No guest reported OOM.
The bundled proxy limitation and the separate Auto allocator in 470
remain outside these results. Report SHA-256
`e13c0484b3ddd57690e0f9a1186ab749b781b9eaa931b3d5009e4127b0a898e7`.

### Reopening Pod CPU and memory resizing

Reopen the 69 [Pod budget cases](#pod-budgets-on-the-resize-endpoint)
on bundled crun. Keep each earlier local failure and its 23 upstream
CI passes. The 36 Guaranteed cases are 580–585, 590–595, 600–605,
610–615, 620–625 and 630–635. The 28 Burstable cases are 642–648,
656–662, 670–676 and 684–690. Cases 694–697 vary equivalent or
missing settings. Case 698 lowers a live memory ceiling below usage
and then restores it.

At `3a27e896` the API rejected the resize with HTTP 422. The focused
regression now exercises changing and introducing a budget through
`pods/resize`. The implementation through `e9c588f9` separates node
grants from applied requests, stages child reductions before parent
reductions and checks live memory before a decrease. The worker test
at `a252a69b` recovers after just one child inherits the new limit and
reverses the change without replacing either container.

The v1.37.3 list-only selection with seed 137003 matched the ten pilots
and all 69 distinct IDs. Static controls 702, 809, 814, 822, 824 and 827
and container controls 719–731 and 734–747 were checked separately.
Selection and local regressions earn no campaign credit.

#### Initial Fedora amd64 runs

On the Fedora baseline with the source tree of `8d81d419`, 634 and 697
failed at line 688 of the stock test before the resize patch. The Pod
lacked `status.allocatedResources`. Case 634 expected 80m and 95Mi,
and 697 expected 2m. Baseline report SHA-256
`649eaf983e46a65d4e8efc0a6096ccdee656f0edab29eeb6ccc5ba5c32ab798c`.

On disposable KVM guests the changes through `db662cc0` passed all 69
cases and 33 controls. The changes through `e9c588f9` passed the ten
pilots and all 33 controls. Stock JUnit selection, `--check-live`,
exit codes and cleanup were verified. Two attempts with a UDP port
collision were discarded and repeated on fresh guests. All 17 fixtures
were removed with no sign of OOM. The sole source difference from those
revisions was an older `src/kube/agent/dra/mod.rs`. Keep these reports
separate from exact revision credit. Summary SHA-256
`396e3dd1da2d1e81587c6f7028dbe90d4becdba94c683be91b1d1c7196b1c96b`.

| Cases | Initial report SHA-256 | Repeat report SHA-256 |
| --- | --- | --- |
| 580, 581, 630, 631, 632 | `ab13fdf6d7034274fd74dc75aac7758f2687a6e904b94d87f3a1e48d711e9e89` | `08fdeadbdec52a67b213cb44d7df14ed8143d0adbbf5945279f5f911e10afea4` |
| 642, 694, 696, 697 | `7674087d6dc08d09a7475f11428785e7b86235b9dd10627c7390c4ecd593c43f` | `fdb694d7fa83116c0d2e36a72c99face9f0d847ab40ee755bc63ad58775500ea` |
| 698 | `070a543b09367558b7d43607525f1337b062d15b11234902e006b52b1066ea07` | `d1676414be9c2cfa4bc0c542493e96529e61996d58b060ba54c3686dc8b190a8` |
| 582, 590, 594, 602, 610, 614, 622, 633, 644, 648, 659, 670, 674, 685, 689 | `861ce2091ba173a933cb840a9a0770ec264dd04727a787d753ef91c48f30bcbc` | — |
| 583, 591, 595, 603, 611, 615, 623, 634, 645, 656, 660, 671, 675, 686, 690 | `6315c36e43fee17690139496aecb5590cba33d7c068c8a31569b54ca7b22cfc6` | — |
| 584, 592, 600, 604, 612, 620, 624, 635, 646, 657, 661, 672, 676, 687, 695 | `f2bec672775b70cc3229644fb16adc0efd3001beb30fcbada8a0d703697015a2` | — |
| 585, 593, 601, 605, 613, 621, 625, 643, 647, 658, 662, 673, 684, 688 | `e003e8db82221fdc63ab7d344d45e2641383dc27c5ba89700351bdf3f19f6f08` | — |
| 702, 809, 814, 822, 824, 827 | `749dcb183da97dfb3fe15ce42a436147e1bbee4925fb43a1d335db7d17f63923` | `2955fd13bed96fa7474abe580175809ec8a07c3ad87858047c0a51cf8430ebb4` |
| 719–731, 734–747 | `3cedec83c23c3c59c94f7b5bb9738820121475a7fc8ab67e59285ca382abe75a` | `35ef3253df761966e6d4e449f8122076a76b73e67200d48735711790d59d4eb5` |

#### Pod resize verification on `7b2abb3b`

**69 new passes, 33 passing controls, no failures, skips or retries.**
The stock Kubernetes v1.37.3 suite ran with seed 137003 and one worker
per fixture. The seven target reports cover the exact inventory once
(B20, B21 and B22 contribute 17, 31 and 21). The last two reports
repeat existing passes. The original failures and upstream CI samples
remain in the catalog and history.

The Fedora amd64 host built a temporary archive. Its product sources and
build inputs matched `7b2abb3b` before and after the release build.
Other campaign files in that archive came from an earlier revision.
Across nine isolated KVM clusters and nine driver VMs, the 27 Ready nodes
ran Ubuntu 24.04.5 amd64 with crun 1.14.1, WireGuard, writable cgroup v2
CPU and memory delegation and no swap. Each had 1 vCPU, 512 MiB of RAM
and separate 8 GiB OS and data disks. Allocatable CPU was 1000m and
memory was 446906368–446910464 bytes. All 81 node checks verified the
running binaries and stable server PIDs. Exact JUnit selection, live
checks, exits, drains and cleanup passed. All 99 ports were released
and no guests, overlays, tunnels or fixture kubeconfigs remained.
There was no OOM evidence.

| Case and Pod UID | Observed parent and child cgroups |
| --- | --- |
| 580 · `4332e0ca-dc2d-475f-9d46-d9cfd72af699` | Parent, app and restartable init quotas changed 8000 → 8500 → 8000 with period 100000 and weight 4. Each child restarted once per change. |
| 630 · `5a33a8b7-2de1-4427-9019-232b29f167cb` | Same quota and weight changes with zero restarts. |
| 642 · `acb309c2-1986-4674-a599-f6ff89f29e1e` | Parent quota changed 9000 → 9500 → 9000 and memory 105 → 110 → 105 MiB. The child kept quota 3000 and 45 MiB without restarting. |
| 698 · `61746375-f719-41bc-971a-e0e611b7d10d` | Both memory ceilings fell from 35 to 30 MiB. At generation 3 the grant was 10 KiB, below the 1998848 bytes in use. Both limits stayed at 30 MiB until generation 4 restored 35 MiB. |

In 698 the node reported `PodResizeInProgress=True` with reason `Error`
and emitted `ResizeError`. Recovery emitted `ResizeCompleted`.
The container kept ID `crun://eca8c2df848c2b5ff0658d6485be5126` with zero
restarts. These runs cover bundled crun. External CRI and fixed-budget
microVMs remain outside the verified resize path.

| Verified artifact | Digest |
| --- | --- |
| Git tree for `src` | `d5c2ea409e0a6a1288bc32e1f4775cb737761c0c` |
| Build inputs SHA-256 | `140cb327281d088523c84e08edbd1531fa18e1298fa48dd53691b91ba8d473fc` |
| Server SHA-256 | `1a4a95fca2c38c48b0fb906d15db88e5fd57b9f50da8623233586b2a3278a77b` |
| Shim SHA-256 | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| Fedora `/var/tmp/lk-plrfinal.4TbBoW6g/FINAL.sha256` SHA-256 | `d54912431f210c975a38ec00ae32b8d47af373617deabe4a67a7573583940b0f` |

| Cases | Original report SHA-256 |
| --- | --- |
| 580, 581, 630, 631, 632 | `84cedf2e2377b3f31234cb2da4b6fadd965bd4214dac42d19b2145f1d184df32` |
| 582, 590, 594, 602, 610, 614, 622, 633, 644, 648, 659, 670, 674, 685, 689 | `cdb33c2a6d1bebbf50d34fd4d7d135287ea820cb1c0f8d1702c13080ced37ca2` |
| 583, 591, 595, 603, 611, 615, 623, 634, 645, 656, 660, 671, 675, 686, 690 | `cd14d4e14b90d982843957b8c875df5f3f2d8e89176a68a36e92f3f01d864c3f` |
| 584, 592, 600, 604, 612, 620, 624, 635, 646, 657, 661, 672, 676, 687, 695 | `8d2fc6dd9f0088b2dcc5e8c9e2bab5f19a0ee56e5b8e92203d0f1a54df800e34` |
| 585, 593, 601, 605, 613, 621, 625, 643, 647, 658, 662, 673, 684, 688 | `06bc38a7433eb288e7f910912e106d9ad988a756d8c88d191dbb42af421c0e58` |
| 642, 694, 696, 697 | `cc0e491471c3f6be5756b3af66c96836822b71a0f447385235b1f221c7f6d273` |
| 698 | `53b51bf45b92175e9faf2428369d758061ed8807292c391b490a1ad6b8a688e4` |
| 702, 809, 814, 822, 824, 827 | `96cd97e00159010cd3149f305c929503e5ca313aedac599d994e72ef2effafcf` |
| 719–731, 734–747 | `55e5a3ffa46ed6ef8bb5bb5139547e3c31f254d11654a95c2adce31c20693421` |

### Enforcing SELinux replay · 2026-12-30

[Per-case evidence](../../compat/nonconformance-selinux-v1.37.3.csv) records the revision, phase, workers and live JUnit SHA-256. Cases sharing a report share its digest. The replay reopened 88 distinct IDs from the 61 enforcing/restart, 26 component and one CSI reviews. It retained 1137 as a separate control. Stock Kubernetes v1.37.3 on Linux arm64 matched all 2,744 names and source locations. The combined preflight selected 63 parallel and 26 serial cases. For each live batch, use the pinned catalog's `--ids` and `--focus`, then `--check-live` on the same IDs. Seed 137003, node OS `custom`, one eligible node, diagnostic builds. The release archive SHA-256 was `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da`.

| Group | New passes | Evidence and remaining work |
| --- | ---: | --- |
| A | 0/3 | 924–926 returned green on `712527b3`. The [final denial assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L310-L320) requires a readable selinuxfs enforcement flag inside the workload. It was unavailable. Independent ordinary, hostIPC and hostPID checks read the same file at c0,c1 and received permission denied at c2,c3. Keep all three open. |
| B | 14/14 | 1135–1136 and 1138–1149. The cold 1135 registration timed out before fixture socket provisioning. The clean rerun included 1137, still credited only to `23086f62`. Case 1142 first observed one unnecessary unstage, then verified stage retention with distinct publications on `b158ee4c`. |
| C | 15/26 | 1159–1167 and 1170–1175 verified node counters and event behavior. 1150–1158 and 1168–1169 returned green but [skip controller metrics](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L1054-L1058) without a discoverable kube-controller-manager. Keep those 11 open. A privileged first holder initially hid the expected 1150 conflict. The retry on `b158ee4c` verified FailedMount, node mismatch and reciprocal events. Direct scrapes independently observed both conflict properties and their removal at the integrated endpoint. |
| D | 1/1 | 1306 on containerd. A privileged-domain rejection blocked the pilot. Clean repetitions on `0f831e12` exercised real CSI hostpath, CRI lookup and stale subPath recovery. The recorded unique mount ID changed from 2147494774 through underlying 2147484081 to 2147495135. |
| E | 28/44 | CSI hostpath 1331–1334, ext4 loop filesystem 2089–2092, bind 2126–2129, symlink to bind 2163–2166, symlink 2200–2203, directory 2237–2240 and tmpfs 2313–2316. Initial local probes 2237 and 2240 found no worker mount. The full local rerun used pinned Pod binds on `563ff93f`. Each quartet covers graceful and forced deletion, worker restart, retained data and unchanged or changed levels. |
| E prerequisites | — | Unrun 1997–2000 need an iSCSI target, initiator and native session and mount lifecycle. 2050–2053 need safe local block-device ownership, formatting and mounting. 2360–2363 need native NFSv3 and 2423–2426 NFSv4.0 exports, PV binding and worker mounts. Do not format arbitrary devices or substitute a directory. |

**Fixture.** The shared amd64 host was inaccessible over SSH. Disposable local QEMU/HVF guests used Fedora Cloud Base Generic 45-1.4 aarch64, kernel 7.2.11-300.fc45, targeted policy 45.23-1, container-selinux 2.251.0-1 and policycoreutils 3.11-2. Enforcing throughout, two vCPUs, 1.5–2 GiB RAM, 8 GiB system and 8 GiB data disks, Btrfs system storage, ext4 worker data and tmpfs. Each guest used a private API, identity, disk and forwarded loopback SSH port. No host policy changes. See [runtime prerequisites](../runtime-integrations.md#selinux-on-linux-workers).

* E-SEL used crun 1.29.1 and bundled networking. Enable the [CSI hook](../../compat/fixtures/spec13a-csi-hook-mount.yaml) only in the disposable cluster. Use `SPEC13A_SELINUX_TMPFS=1` on the privileged mock helper. Provision only fresh driver sockets and the dedicated registry for the test sidecars. Check both stage and publish flags, mountinfo, file and process contexts and Pod I/O. The default enables SELinuxMount. Use `--selinux-mount-rwop-only` only for 1138, 1140, 1168, 1169, 1174 and 1175. SELinuxChangePolicy and SELinuxMountReadWriteOncePod are locked on.
* E-CSI-CRI, E-CSI-restart and E-local-restart used containerd 2.4.3 with SELinux enabled, runc 1.6.1, crictl 1.37.0 and runtime CNI. Separate API and worker services shared the isolated guest. For restarts use the local provider, private SSH and a kubelet.service alias to the real worker. Provision only the empty dedicated local PV or the fresh ext4 loop root and empty lost+found as container_file_t. The worker selected the levels. Verify process labels, same and changed file categories (c0,c1 to c98,c99), heartbeat and data. Privileged processes can run as spc_t:s0.
* On `c1bccc4f`, both runtimes preserved distinct automatically allocated Pod levels across restart and matched init and application labels. Ubuntu 24.04 with crun 1.14.1 retained ordinary emptyDir and enforced AppArmor, and rejected explicit SELinux options. Neither this control nor native gauge scrapes add upstream credit.
* End checks required no Pods, claims, PVs, attachments, test mounts, registration sockets, Pod directories or CSI journal entries. Remove the hook policy and binding before destroying the guests. This first run covered arm64. No stock cluster comparison was performed.

### Enforcing SELinux on Fedora amd64

A separate release replay used three disposable KVM guests on the linked
Fedora host. A private build archive based on the previous Pod resize
work received the SELinux changes through T3. The SHA-256 of the Git
tree listing for the 356 entries under `src`, `Cargo.toml`, `Cargo.lock`,
`build.rs`, `dev/cargo` and `bench/csi-expansion-proxy` matched
`c7f0c665` at `c302f8a139387a40e2d9b4745f5038a920b001d233e78935aae45b64ce768830`.
The stock v1.37.3 preflight selected 13 parallel and three serial cases.
This replay adds no new IDs to the 58 credited above.

* **924–926.** The three reports passed the live selection check. The
  workload could not read the enforcement flag. Separate checks for
  ordinary Pods, hostIPC and hostPID read `hello` with matching categories
  and received `Permission denied` with different categories. All three
  remain open.
* **1306.** The pilot pre-created the plugin directories before the
  agent could claim them. After correcting the fixture, the observer saw
  the original bind mount, the underlying directory and a new mount of
  the same source inode. The clean rerun passed.
* **1331–1334.** All four CSI hostpath cases passed with four worker PID
  changes, matching file hashes across replacements and both unchanged
  and changed MCS levels. The API and CSI journal cleared. Inactive driver
  sockets and empty mount directories remained after the suite.
* **1135–1137, 1142 and 1149.** The first mock run stopped because the
  fresh ext4 backing left projection symlinks unlabeled and the service
  could not enter the helper's privileged domain. The fixture restored
  default labels on the guest storage parents and launched the helper
  from an authorized guest login. The rerun verified the context alongside
  `noexec` and `noatime`, both no-context controls, one stage for two
  same-label publications and a new stage for c98,c99. Case 1137 remains
  credited once.
* **1150, 1153 and 1163.** The first two still bypassed the controller
  scrape. Independent samples showed both directions of the label and
  change-policy conflicts, reciprocal events, FailedMount, node mismatch
  counters and gauge removal. Case 1163 showed no mismatch increase.

All 16 selected cases passed `--check-live` after retries. Eleven exercised
their intended assertions including 1137. The other five remain open.
There were no changes to the upstream tests or host policy. The fixture
removed inactive sockets after checking for listeners, empty test
directories and the admission hook. It verified empty API resources,
mounts, registration sockets, Pod directories and CSI journals, then
destroyed the three guests, credentials and temporary build material
and verified port release.

**Reproduction.** Each Fedora Cloud 45-1.4 guest ran kernel
7.2.11-300.fc45.x86_64 with enforcing targeted policy 45.23-1,
container-selinux 2.251.0-1, policycoreutils 3.11-2, one vCPU and
separate 8 GiB Btrfs system and ext4 data disks. Two crun 1.29.1 guests
ran with 512 MiB and bundled networking. The 2 GiB containerd 2.4.3 guest
used SELinux-enabled CRI, runc 1.6.1, crictl 1.37.0 and bridge CNI.
The separate API service kept PID 2041 throughout the worker restarts.
The 1306 mount IDs changed from 2147486397 through 2147484068 to
2147486763 while restoring inode 5801.

The locked musl release build used rustc 1.100.1 and the amd64 PGO
profile. The mock admission policy and both selectors matched the supplied
revision. The runner and embedded reference documentation came from the
earlier archive. Batches used one worker, seed 137003 and node OS
`custom`. On Fedora, `/var/tmp/lk-selinux.jYJDWyEM/evidence/reports.json`
indexes live JUnit hashes and both interrupted pilots.

| Artifact | SHA-256 |
| --- | --- |
| litek8s | `eb1e05000c07c66ff3c24656ca9d82d395c91448a88fd6989e3ab35f1f9828d6` |
| litek8s-shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| Kubernetes v1.37.3 linux-amd64 | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| evidence/reports.json | `4699681e4148a5da054cd91a2a919546a1eefcde4ec04b9315949a0d7756f9aa` |
| SHA256SUMS | `072d7c4975461ac334e383229e5bcba30f4acbda889492e5abc9cbb274be24af` |

### Dedicated storage on an enforcing worker

A separate Fedora Cloud 45-1.4 aarch64 guest verified 16 more cases.
It ran kernel 7.2.11-300.fc45, targeted policy 45.23-1, container-selinux
2.251.0-1 and policycoreutils 3.11-2 with enforcement active throughout.
The guest had two CPUs, 2 GiB RAM, Btrfs system storage, ext4 worker data,
containerd 2.4.3 with SELinux, runc 1.6.1, crictl 1.29.0 and bridge CNI.
The streaming listener was pinned to 127.0.0.1:10010. A first local-device
pilot failed with the distribution's random port. See the
[registration procedure](../runtime-integrations.md#register-dedicated-filesystems).

| Cases | Revision | Evidence from the disposable guest |
| --- | --- | --- |
| 2050–2053 | `7f6be4f1` | The fixture verified the new 20 MiB loop backing file, size, all-zero contents, absence of signatures and mounts, then formatted only that device as ext4. The agent checked the PV UID, direct path and UUID. Four fresh devices reused the same loop number. |
| 2360–2363, 2423–2426 | `e9ac38e9` | The upstream provisioner v4.0.8 created eight dedicated RWOP exports. Confirmed the actual TCP mount version (3 or 4.0), default `nfs_t:s0` file policy, process levels, readback and external reclaim. Fedora already permitted access. No NFS relabel or boolean change. Installed nfs-utils 2.9.2-1.rc1. |
| 1997–2000 | `1d60f679` | The privileged upstream 2.7 target created one disposable file-backed LUN per test. The guest administrator used iscsi-initiator-utils 6.2.1.12-1 to log in via loopback, register the existing ext2 filesystem for the ext4 driver, verify unmount, log out and remove each session record. The target image reused a UUID. The worker also required the active IQN, portal and LUN. |

Each group ran the original v1.37.3 specs with seed 137003, one worker,
local provider and SSH to an independently restartable agent aliased as
`kubelet.service`. Both deletion modes and both MCS transitions ran.
The replacement read the original 64 bytes. The first process used
`s0:c0,c1`, the next either that level or `s0:c98,c99`. Device mount
contexts matched the consumers. NFS retained its filesystem label.
Checked worker stops, mount records, effective labels and empty Pod,
PVC, PV, attachment, sandbox and mount inventories. Mixed-build pilots
received no credit. The [case ledger](../../compat/nonconformance-selinux-v1.37.3.csv)
records the verified JUnit hashes. These are development builds.

At this stage the three conditional emptyDir cases required the upstream
reader to see `/sys/fs/selinux/enforce`. The guest's installed policy grants
`container_t` directory search but no file read on `security_t`, the type
of that kernel file. Exposing selinuxfs alone would not enable the assertion.
Keep the independent denial evidence separate.

### Authenticated SELinux controller metrics

**85 of 88 verified.** On six disposable Fedora 45 amd64 guests with
enforcement active, 1150–1158 and 1168–1169 passed the original serial
tests and `--check-live`. Each guest ran a single crun 1.29.1 worker.
The release binary matched the earlier `c7f0c665` build. The final two
cases used `--selinux-mount-rwop-only`.

The pinned grabber discovers a controller Pod by name and checks its logs.
For E-SEL-metrics, pair the real CSI mount fixture with the
[discovery tunnel](../../compat/fixtures/spec13a-controller-metrics.yaml).
Build [the Go helper](../../bench/csi-expansion-proxy/cmd/metrics-tunnel/main.go)
statically, put it in a private scratch image and supply the guest's
private API address. The Pod forwards loopback port 10257 to the integrated
API on 6443. The original client authenticates over end-to-end TLS. The
tunnel cannot generate a metric or change an HTTP status. Keep it confined
to the disposable fixture and remove it after the run.

All eleven cases had a successful stock port-forward and authenticated
`GET /metrics` (HTTP 200), traffic in both directions, both gauge label
directions, reciprocal events and the expected worker counter. No controller
assertion was skipped. Repeat 1154 captured the transient gauge missed by
the first observer. Only the repeat earns credit. The
[separate controls](../../compat/nonconformance-selinux-controls-v1.37.3.csv)
retain the earlier direct observations, initial 1154 and four successful
local-device repeats on `1d60f679`. Case 1137 keeps its original credit.

The Fedora report is `/var/tmp/lk-kcm.UuXl1vsB/report.md`. All 416
checksums verified. The SHA-256 of `evidence/index.json` is
`fa5d34b6ea97432f23153a8565770adee1343ef22e6fb848af3c19c35ccabefc`.
Transient socket setup denials recovered under the existing policy.
The six guests and the local storage guest were destroyed. The default
Rust suite passed 2,050 tests with five existing ignored tests. The 99
compatibility tests and the Go tunnel and mock-mount race tests passed.

### Enforcing emptyDir denials · 2026-12-30

**88 of 88 verified across revisions.** The unmodified v1.37.3 tests for
924 (ordinary), 925 (hostIPC) and 926 (hostPID) each executed the
[conditional denial assertion](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L315-L320).
The earlier crun results remain conditional controls. Case 1137 keeps its
original credit. Only the final three-case report earns new credit here.

A read-only bind of the kernel flag alone still gave the confined process
`Permission denied`. For E-SEL-status, the guest exposes only the current
enforcement bit through a [read-only FUSE view](../../compat/fixtures/spec13a-selinux-status.c).
The helper drops groups, UID and GID privileges, has no effective
capabilities and sets `no_new_privs` before opening the real selinuxfs
inode. It measures the payload for size-aware readers and reads the kernel
again for each request. No values are cached or supplied on error. Only
the view has `container_file_t:s0`. The kernel file kept `security_t:s0`.
Use this extra visibility only in a dedicated disposable guest.

* Fedora Cloud 45 arm64, kernel `7.2.11-300.fc45.aarch64`, targeted policy
  45.23-1, container-selinux 2.251.0-1, containerd 2.4.3, runc 1.6.1,
  FUSE 3.18.3. Two CPUs, 2 GiB, Btrfs for kubelet volumes and ext4 for
  litek8s data. This was a diagnostic run on `1d60f679` with bridge CNI,
  `runtime/none`, seed 137003 and one worker.
* In the guest, install `fuse3`, `fuse3-devel`, `gcc`, `pkgconf-pkg-config`
  and `audit`. Build with
  `gcc -O2 -Wall -Wextra -Werror spec13a-selinux-status.c -o enforcing $(pkg-config --cflags --libs fuse3)`.
  Run as a root systemd service before creating Pods. Check the mount
  and compare the bytes to the kernel file. For the SELinux-enabled
  containerd runtime, use `ctr oci spec` as `base_runtime_spec` with one
  extra bind from `/run/enforce-view` to `/sys/fs/selinux` using
  `bind,ro,nosuid,nodev,noexec`. The view contains only `enforce` and
  rejects write opens with `EROFS`. No production configuration changed.
* Capture `openat` records with `auditctl -a always,exit -F arch=b64 -S openat -F subj_type=container_t`.
  Ensure task auditing is active before starting containerd. In tracefs
  register `r:lk_selinux/permission selinux_inode_permission result=$retval:s32`
  in `kprobe_events` and enable it in a fresh instance with filter
  `result == -13`. Collect only the run interval. Alongside `--check-live`
  for `924,925,926`, run the [verifier](../../compat/fixtures/spec13a-selinux-verify.py)
  with the raw audit log, helper journal (`-o cat`) and instance trace,
  in that order. Reject lost events or an incomplete sequence.

Two three-case runs passed both checks. In each sequence the writer and
a second Pod read the same `container_file_t:s0:c0,c1` inode. Under
`container_t:s0:c2,c3` the third Pod read byte `0x31` and then got
`EACCES` opening `/mounted_volume/TEST`. The SELinux hook returned
`-13` for that exact PID. Final evidence in execution order follows.

| Inode | Create and read audit IDs | Flag audit ID / PID | Denial audit ID / PID |
| ---: | --- | --- | --- |
| 73 | 5130, 5187, 5228 | 5303 / 9883 | 5332 / 9903 |
| 42 | 5413, 5470, 5511 | 5586 / 10683 | 5615 / 10702 |
| 165 | 5684, 5741, 5782 | 5915 / 11300 | 5944 / 11319 |

The final JUnit SHA-256 was
`e2fa066bf28e584a0dd566eb8789d75dd9e73a5e13d3e1cc5b04ba72db51a7d4`.
Enforcement stayed active. Policy and boolean digests matched before
and after. No trace or audit events were lost. Pods, CRI containers and
sandboxes, volume directories, claims, PVs and attachments cleared.
The probe and view were removed and the guest destroyed.
The local evidence bundle `selinux-924-926.zip` contains the original
runner output, audit extracts, status reads, trace, fixture sources and
checksums. SHA-256
`09056650d2a9848c7ed251ea36a823ab5a0daff864478eca860ce4300a89928c`.

### Native NFS client verification

The [NFS inventory](../../compat/nonconformance-nfs-v1.37.3.csv) reopens
the 104 original IDs, including 49 P0s. None of the earlier failures
was P0. The three failures were 1533 (P1) and 1073–1074 (P2).
The other 101 originally lacked a compatible setup. Keep the old CI
sample, binding controls and exclusion reasons. A successful replay
moves its original reason and source to the replay table. The
[attempt log](../../compat/nonconformance-nfs-attempts-v1.37.3.csv)
records each result, worker digest, JUnit hash and both exit codes.

The [NFS replay plan](13a-nfs-plan-v1.37.3.csv) lists the 102 verified
IDs in steps E98–E120. Match each step to its [fixture](13a-nfs-fixtures-v1.37.3.csv)
by `config`. Base B is the [small-host fixture](../../CONTRIBUTING.md#small-host-fixture).
These extracts cover only NFS. The review tool's `--plan` option requires
the full 2,744-case plan.

| Date and revisions | Moved from review | Cumulative passes | Cases still open at that point |
| --- | --- | ---: | --- |
| 2026-12-30 · `f34ad272`, `97a4afd5`, `45109dc1`, `dc769176`, `f88cfe44` | H01, H03 → E98–E118 | 100 | 1073, 1074, 2343, 2406 |
| 2026-12-30 · `4f7946ef` / `e07c63a3` | H01 → E119–E120 | 102 | 1073, 1074 |

**Linux arm64, 2026-12-30.** 34 distinct passes (9 P0), three failures
and 67 unrun. No selected skip. There were 45 case executions in 18
driver runs. Six failed executions include the earlier attempts at 1533
and 2576 and both 2359 attempts. Five successful repeats add no credit.

| Fixture | Newly verified on `97a4afd5` | Assertion and backing |
| --- | --- | --- |
| E98 | 1533 | Stock external provisioner, 1500Mi Filesystem PV, binding, release and external deletion. No consumer. |
| E99 | 2329, 2332, 2357, 2375, 2376, 2379, 2380, 2381, 2383, 2384 | NFS v3. Two PVs on one export, writer and replacement reader with mount options, file sizes and checksums, immediate and delayed generic ephemeral claims. |
| E100 | 2392, 2395, 2420, 2438, 2439, 2442, 2443, 2444, 2446, 2447 | Same assertions with the nfs driver and TCP vers=4.0. |
| E101 | 2574–2576, 2578–2584 | Stock server on /exports, v3. Transition timestamps, writing with supplemental group 777, prebinding in both directions, repeated PVC references and unequal PV and PVC counts. |
| E102 | 2564–2566 | Same server. Private SSH and local provider stopped the real worker three times. Verified 64-byte readback, graceful and force deletion while stopped and disappearance of the UID mounts. |

The matching v1.37.3 binary ran unmodified with seed 137003 and one
Ginkgo worker via the Spec 13 driver. Each run used a fresh driver VM.
Three disposable Ubuntu arm64 guests on each private QEMU/HVF LAN used
one vCPU, 512 MiB and separate 8 GiB system and data disks. E98–E100
used containerd 2.1.6. E101–E102 used crun 1.14.1. For local-provider
runs the driver generated a guest-only SSH key and used a service alias
to the independent agent on each worker. No API process was restarted
by the tests. Follow the [registration instructions](../runtime-integrations.md#native-nfs-on-linux).
Watch the actual server Pod IP and PV UID, install the exact grant on
eligible nodes and compare the export, flags, version and Pod UID to
mountinfo. Check selection, JUnit, both exits, reclaim and empty mount
and resource inventories before destroying the fixture.

* On the interim crun build, 2359 could not export the backing directory.
  Ganesha reported operation not permitted obtaining a file handle.
  Containerd on `f34ad272` provisioned and bound it, but the injector
  requested an SELinux label on a worker without SELinux. Keep the
  existing syscall and label requirements. The first failed fixture
  retained a StorageClass until destruction.
* On `f34ad272`, 1533 found a nil PV mode. Its failed cleanup left a
  released PV for operator cleanup. The rerun verified deletion by the
  provisioner. The original 2576 writer mounted v3 but lacked group 777.
  Its replacement passed with the PV group. 2328, 2391 and 2577 repeated
  their old controls. 2576 and 2395 passed again on `45109dc1`.
* Both inline clients in 1073 and 1074 reached the real mount. After
  stopping nfsd, both failed at kubelet.go:424 because deletion succeeded.
  The tests require an error and a lingering mount before recovery.
  The worker detaches its own target after container removal. Both UID
  mounts disappeared. The later checks also assume NodeExternalIP and
  a kubelet-specific mount layout. Keep these cases open.

**Local controls only.** A dedicated guest exported /srv/nfsytj with
root squashing to two worker addresses only. Verified cross-worker writes
and reads over each version, Pod replacement, read-only denial, unchanged
mount IDs after agent restart, PVC protection, Retain, cancellation and
recovery during outage with an unrelated Pod running. On `710b4ee3`
the private Linux fixture pinned files and directories, rejected escaping
subPaths and removed stale binds after deletion. Containerd on `caab29b6`
read both protocols across nodes through subPaths. On `45109dc1` crun
retained nosuid, nodev and noexec on both the writable v4.0 subPath and
read-only root. CRI cannot promise those explicit bind restrictions.
All Mac-run guest disks, networks, SSH keys and kubeconfigs were removed.

| Linux arm64 | SHA-256 |
| --- | --- |
| v1.37.3 test archive | `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da` |
| kubectl | `da160b41491cc5c5e575d78bb665810fb900f70fad666d834094b24ec56d304f` |
| Ubuntu E98–E101 | `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e` |
| Ubuntu E102, 1073–1074 | `ea34206e23c020547e9545654f3ac9369bfd6e02b5d29e0686b143a14cbe73a7` |
| nfs-provisioner (containerd) | `c825f3d5e28bde099bd7a3daace28772d412c9157ad47fa752a9ad0baafc118d` |
| nfs-provisioner (crun) | `ebc36365e98a5836752b49660918eb130f59e91e1809905870da5718b63bd718` |
| volume/nfs (crun) | `82e749540d1ab6923c8f3f5f2d28412981f6aec36d0870b764043da199b65af2` |
| busybox (containerd) | `690925c6f3493b235eb590113f8c481564dcd4f1962cf7d5b321f185980721ef` |
| busybox (crun) | `ab06da67222b483428ae6f6c48ba213a76b09f988e9544a8c07cbb766e87fa03` |

**Fedora KVM, Linux amd64, 2026-12-30.** The first eight verified
runs added 14 distinct cases (10 P0) without repeating any arm64
pass. The unmodified v1.37.3 binary ran with seed 137003 and one
Ginkgo worker. Driver, exact checker and cleanup all returned zero.
No selected case skipped. The first 2359 setup stopped before a live
test. Its next attempt failed during injection because CRI chose a
random streaming port. Cleanup initially required a directory even on
an unused worker. A separate check found no resources or mounts.
Configure containerd streaming on loopback port 10010. The first
2367 JUnit passed but the outer driver exit was lost. Only the
independently observed rerun earns credit.

| Fixture | v3 | v4.0 | Verified behavior |
| --- | --- | --- | --- |
| E103 / E104 | 2359 | 2422 | The injector wrote and checked index.html. A replacement client checked its contents on the same PV. |
| E103 / E104 | 2367, 2368 | 2430, 2431 | Two distinct exports, readback and rewrite after recreation on another worker and on the same worker. |
| E103 / E104 | 2369–2371 | 2432–2434 | Concurrent clients on one or two workers. The upstream read-only pair checks startup only. The static controls separately verified write denial. |
| E105 / E106 | 2364 | 2427 | Local provider with SSH, distinct worker PID after restart, same API PID and mount ID, seeded 64-byte readback. |

Use three Fedora Cloud 45-1.4 guests, one vCPU, separate 8 GiB system
and data disks, 2 GiB RAM for package setup and 512 MiB with default
zram for tests. Use SELinux enforcing with container-selinux,
containerd 2.4.3 with SELinux, runc 1.6.1 and bridge CNI. Give the
driver a fresh Ubuntu guest. The upstream nfs-provisioner v4.0.8 ran
Ganesha. Each four-case group recorded 11 mounts on five exports.
The raw and static controls also passed on both builds with a dedicated
Ubuntu KVM server and two crun workers. The export allowed only the two
clients, with synchronous writes and root squashing. After root write
denial, UID and GID 1000 worked. Grant withdrawal, unavailable export,
independent Pod startup, restart, survivor I/O and Retain were checked.
All guests, credentials, tunnels and disks were removed.

The first build used the verified archive and reverse patch check.
The second used the source-only diff to `97a4afd5`. Five changed blob
pairs and 343 unchanged source files matched. Other build inputs stayed
at `f34ad272`. The first batch did not include the subPath changes.
The Fedora ledger and manifest cover the scoped reports, frozen runner,
observer output, actual process hashes and teardown.

| Linux amd64 | SHA-256 |
| --- | --- |
| v1.37.3 | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| e2e.test | `8cc673218a2768e651d477de460ecb10cf3eed5ac645d64de610f47076075671` |
| f34ad272 tar.gz | `369760927a795f7aa4e4d5de30289d4798c90e6db306584300de17bf9e60cce4` |
| f34ad272..97a4afd5 src | `95fa6d322622cbbc8280deb810416a338c98ef434532a05a93e7745639d8cd6b` |
| Ubuntu | `04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94` |
| nfs-provisioner v4.0.8 | `c825f3d5e28bde099bd7a3daace28772d412c9157ad47fa752a9ad0baafc118d` |
| evidence/verified.csv | `7a0091360b1fa4ead720db30b135a54d42d01b8a19c3c629b759c69eebe7a2ef` |
| SHA256SUMS | `bbb91df8e74c65979988da8b5d10ba5fd9a7d890c3085c7a3b67b5bfb58b4cf6` |

**Block controls and stale handles on arm64.** A later Ubuntu cluster
used the E102 image with crun and the `45109dc1` worker. The 2387
and 2450 runs both bound a static Block pair. The upstream event wait
timed out and both tests passed their Pending assertion. The only
observed cause was rejection of the requested SELinux label. Record
both as unverified even though JUnit, driver and checker were green.
Verify a FailedMount event for the actual device before assigning credit.

After restarting the private LAN switch and installing `f2d8cf43`, a
separate client requesting a raw NFS device received FailedMount. An
unrelated Pod declaring unused Block and inline volumes ran without
publishing either. The v4.0 bind restrictions, read-only denial,
release and server-side retention also passed. The Linux fixture
reproduced ESTALE when a directory was replaced by a
file. The fix in `3f76eebc` rechecked mount ownership and replaced the
stale slot on both protocols. The shared mount helpers subsequently passed 141 Linux
tests and three privileged mount checks. These controls add no credit.

With a running crun client on `f2d8cf43`, replacing the directory on
the server caused a temporary CreateContainerError on restart, even when
the reported inode numbers matched. After the refresh in `dc769176`,
three replacements per protocol read the new contents on the first
restart without a failed start event. All six checks used the same
private server and one authorized worker. The final worker SHA-256 was
`fc228df6c02d2d32d4a914392059ceb364faab8feb1b548741178a204e81c12f`.
No mounts or workload resources remained at teardown.

**Second Fedora KVM batch.** Eight further runs with the same enforcing
guest profile verified 20 new IDs (6 P0) on `45109dc1`. Individual runs
used one Ginkgo worker, grouped runs used two. All used the skeleton
provider and seed 137003. All three exit codes were zero. No selected
skip. All 680 source checksums and the reverse patch check matched.
The live PGO release used 64 code generation units. The default build
also succeeded but did not run these cases.

| Fixture | v3 | v4.0 | Evidence |
| --- | --- | --- | --- |
| E107 / E108 | 2387 | 2450 | Bound Block pairs, actual device requests, FailedMount for raw block access, no SELinux rejection and no publication. |
| E109 / E110 | 2358 | 2421 | Executed the supplied script on the dynamically provisioned volume. |
| E111 / E112 | 2344–2351 | 2407–2414 | Multiple subPaths, files, existing and new directories and read-only mounts. |

The 18 positive cases used 20 consumer Pod UIDs, 18 exports and 28
subPath binds. All grants, mounts, guests, keys, tunnels, switches and
disks were removed. Across the arm64 and first two Fedora batches,
68 distinct cases passed, including 25 P0s. Two failed and 34 remained
unrun. Keep the two Ubuntu Block observations separate from the Fedora
passes. The earlier missing driver exit is recorded as incomplete.

| Linux amd64 | SHA-256 |
| --- | --- |
| Fedora Cloud 45-1.4 | `50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0` |
| 45109dc1 tar.gz | `c52249d29023f04a7a08b8716b04668447731df7fb6ef7aaed83c6f8b77ce728` |
| PGO ×64 | `db3fbceb1f997ec0cd583c2b4887133716de1f60c9b3a0195f549c186636de04` |
| PGO ×1 | `5253eb5cbed00cbf7f83266a556e62cd82c89afd88b3f3626ce0e2f1a5de34d0` |
| evidence/attempts.csv | `3f7f627c60ed127082ff435f43cb44ae31941f3dcb0fc1b5eafb431f8c5285cd` |
| SHA256SUMS | `b3f75a32489adce55d5f71ae92433271584d3cd362f551640a7a31f0cac44b6c` |

**Third Fedora KVM batch.** On `dc769176`, 30 of the 32 selected cases
passed (22 P0). Two failed and none skipped in 20 driver runs. The
same enforcing Fedora setup used containerd 2.4.3 and a fresh Ubuntu
driver guest per run with two vCPUs and 3 GiB. The unmodified amd64
v1.37.3 binary used seed 137003, skeleton for ordinary cases and local
with SSH for worker disruption. The checks covered 683 source and
runner entries before and after testing, the reverse patch, the running
worker and API hashes, JUnit, exact selection and cleanup. The musl
PGO build used 64 code generation units. All 12 NFS unit tests passed.

| Fixture | v3 | v4.0 | Verified behavior |
| --- | --- | --- | --- |
| E111 / E112 | 2338–2342 | 2401–2405 | Unmount after directory removal. Invalid targets produced CreateContainerConfigError for subPath before the container ran. |
| E111 / E112 | 2352, 2353, 2356 | 2415, 2416, 2419 | File and directory clients restarted and stabilized. A separate read-only client could not write. |
| E113 / E114 | 2385, 2386, 2388, 2389 | 2448, 2449, 2451, 2452 | Inline and static clients executed scripts and read index.html through a second Pod on the same kernel server export. |
| E115 / E116 | 2374, 2390 | 2437, 2453 | Bound claims, Running Pods with no references to the volume and independent checks for absent publications under the actual Pod UIDs. |
| E117 / E118 | 2354 | 2417 | Real worker stop, force deletion and restart. Both the NFS root and subPath were present before deletion. No UID or global mounts leaked. |

The v3 switch exited during the restart stability check. Both clients
had already restarted. Restoring the private switch on its reserved port
allowed leases to advance and the original run to finish. All guests,
credentials, networks, mounts and disks were removed.

Graceful deletion in 2355 and 2418 failed at storage/utils/utils.go:216.
The NFS root and bind were gone. The UID still had a separate ext4
emptyDir for the liveness probe until orphan collection about a minute
later. A restarted worker can receive a deleting Pod without preparing
volumes. A regression reproduced the leftover scratch store. With
`f88cfe44`, the worker checks the full UID label and the declared
emptyDirs after runtime removal. The regression and 15 other teardown
tests passed. If runtime inventory fails, orphan collection still applies.

At this checkpoint, 2343 and 2406 were unrun. The stock test at testsuites/subpath.go:1093
requires `/var/lib/kubelet/pods/<UID>/volume-subpaths/*/*/*`. The native
slots live below `pods/<UID>/nfs-volumes/<volume>/volume-subpaths`.
On each protocol a separate control detached the actual bind, retained
the root, restarted the application once, read the sentinel through the
restored bind and verified a new marker from the server. Neither control
earns upstream credit. For a stock replay, first establish whether the
worker can support the standard slot layout while preserving ownership
and recovery for existing mounts. For 1073 and 1074, compare the
upstream deletion wait with worker cleanup under outstanding client I/O.
Keep immediate cleanup when the runtime confirms removal.

| Linux amd64 | SHA-256 |
| --- | --- |
| dc769176 tar.gz | `3802fb6054c51df54bf8bfa7478d2757f4ae586ea2d2cd6dbe4180abccbcfe36` |
| sources.sha256 | `19e7e8c05e90d69b8f5b84c49cfc8b9039f0133f5bd72bcb48b10a64a906efeb` |
| PGO ×64 | `01d0f5a52c388663238c59f8ff439a4f0ddef95ee231ec4c97a7ac5b4ffc87a4` |
| shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| evidence/attempts.csv | `f823d9105bbca188939034c8c5bb84bb360a4d5e509424a4faddac4e5781c3da` |
| evidence/index.json | `5b737a45c575c715e3dcb94ce21aee99032769984edabfd3f752de9224e56ec2` |
| SHA256SUMS | `355bd134f7fec3ff38e8ab80acb534a06d3b8c285a2574d5545aace85a5ea495` |

Through this batch, 102 of the 104 original IDs ran. There were 98
distinct passes (47 P0), four failures (1073, 1074, 2355, 2418), no
selected skips and two unrun cases (2343, 2406). The 115 execution
records include nine failures, five repeats, two unverified results
and one incomplete result. Only the 98 verified passes count.

**Graceful deletion on Fedora KVM.** The first reruns of 2355 (E117,
v3) and 2418 (E118, v4.0) passed on `f88cfe44`. Each used the third
batch profile, the local provider with SSH, seed 137003 and one Ginkgo
worker. The unmodified tests requested 30 seconds of grace. Driver,
exact checker and cleanup returned zero. Both SSH checks found no UID
mounts or subPath entries. Independent samples confirmed the NFS root,
subPath and probe emptyDir while the worker was stopped. The first
samples with all three gone were 2.713 s and 2.380 s after service
start respectively. Both PIDs changed, leases advanced and no mounts
reappeared in the next nine seconds.

All 683 source hashes and both reverse patch checks matched. Reversing
the change to pod.rs reproduced the third batch source. Both build
shells ended early. Reattaching to the original jobs confirmed zero
exit codes for the PGO build and the focused regression. No test
retries. All owned guests, disks, switches, keys and grants were removed.

**Original NFS set after batch four.** Of 104 planned cases, 102 ran and 100 passed
across revisions, including all 49 P0s. 1073 and 1074 failed. No
selected case skipped. 2343 and 2406 remain unrun. The 117 execution
records preserve all nine failed attempts, five repeats including the
three outside controls, two unverified results and one incomplete run.

| Linux amd64 | SHA-256 |
| --- | --- |
| f88cfe44 tar.gz | `22de5b28a3b93031ac92d76cc794ec2fc23a2ec6ab83ad14ea3bc66e8ba812d9` |
| sources.sha256 | `1da186142cc62fc77132d068ede3289a96458f5f14abaf498994c9163caf62e4` |
| PGO ×64 | `1a1209e150295fd9ceba5eb8e1fba5aa6f322b97a57fa98c1da6a66b7d4d63f6` |
| evidence/attempts.csv | `05d8432d5b5deedb2ca0f2caefaf52c3df9e67f585ea6b193f8822bb55d03835` |
| SHA256SUMS | `888170c7612f13833006da1d7a5fc84f14824ea59dd59a83634f9c96975d26ff` |

**Four remaining cases on Fedora KVM.** With `4f7946ef` the worker
publishes real NFS binds in `pods/<UID>/volume-subpaths/nfs~<volume>`
under the node directory. Existing legacy slots retain their original
owner and location. The export mount and intent stay in the private
NFS tree. No synthetic mounts or changes to the teardown deadline.

Three fresh Fedora 45 guests each had one vCPU, 512 MiB, separate 8 GiB
OS and data disks, enforcing SELinux, containerd 2.4.3 with SELinux and
crictl v1.37.0. Workers used `--node-dir=/var/lib/kubelet --disable-csi`.
Automatic CSI startup created the pods directory before the fresh-store
guard ran. The guard stayed in place. The API and all workers matched
the Linux amd64 build. Both reverse patches and 3,393 inputs checked
out. Each ID ran alone on stock v1.37.3 with seed 137003. All four
driver and checker pairs returned 1 with one JUnit failure each.

* 1073 and 1074 used the local provider with SSH. Both mounted the
  supplied server over TCP v3. The active client read its write back
  (22 bytes on the server). The other client slept. After the suite
  stopped nfsd, the first samples with neither mount nor UID directory
  came 1.232 s and 1.769 s after the respective whole-second API grace
  deadlines. The worker PID stayed stable and the server was still down.
  An unrelated Pod on another node passed 157/157 exec probes, including
  52 during the outages.
* Both tests require DeletePodWithWait to fail at
  `test/e2e/node/kubelet.go:424`. It succeeded. The checks for a lingering
  mount, server restart and subsequent cleanup never ran. Keep both
  failures open. Preserve prompt detach after confirmed runtime removal.
* 2343 and 2406 used the skeleton provider. The stock v4.0.8 provisioner
  started Ganesha but SELinux denied access to the projected token link.
  Both links (`token` and `..data`) had `container_var_lib_t:s0` while
  the regular file had `container_file_t` and the Pod categories.
  The PVCs timed out before any bind recovery assertion. Both leftover
  StorageClasses were identified by UID and removed. No token data was
  collected. The guests, grants, mounts, keys and networking were removed.

The privileged lifecycle control passed on both protocols after the
fixture enabled v4.0 and retried mountd. It detached and repinned the
real slot. All 19 subPath unit tests passed. The first NFS run passed
12/13. The teardown test observed a busy lock after dropping its handle.
Three parallel reruns and one serial rerun passed unchanged. No control
or rerun earned new credit.

**Teardown test follow-up.** A controlled fork on macOS reproduced the
busy lock. A child can inherit the descriptor until exec, so closing the
parent's handle need not release the lock. The original run did not trace
which process held it. In `38000115` the test keeps a duplicate to model
the mount helper, checks for `WouldBlock`, then explicitly unlocks the
duplicate. It still checks that cleanup waits for confirmed container
removal. Production locking and cleanup are unchanged. Fedora passed
13 NFS and 19 subPath tests. All 100 parallel runs of the NFS suite
passed (1,300 checks including 100 runs of the teardown test), without
retries or skips.

| Linux amd64 | SHA-256 |
| --- | --- |
| 4f7946ef tar.gz | `b4c8bcce145f6bbaf2378d1f4596cd097c6f2d4df0f2c85d179662b33acf7f0a` |
| sources.sha256 | `9241598962be0d30f131d69fe9ecbf0f552c965a765beb67d9db5b363a69b10a` |
| PGO ×64 | `3a7f2fc044dcdc9d1fe9a8402920f19da91cda8f853690b4cf6735a3385cb411` |
| evidence/attempts.csv | `7c2a67688671375f7f0ab102f3f8967de256390c05b8490fdb42ffd2de98b69d` |
| evidence/index.json | `d231cdde4de4021c1c31ea56e9a4998bf2e82470dd1ef34fb9e344ffa81691cf` |
| SHA256SUMS | `dcfe1b7e90e2b5c8c08da567de6ac503e861babc0c0f995002d2d542fe2354de` |

**Recovery with SELinux enforcing.** On `e07c63a3` the atomic writer
labels its own links before switching versions. It drops unpublished
versions when labeling fails. The generic volume walker still skips
links. All four provisioners ran confined. Both links and the regular
token file had the Pod's categories and `container_file_t`. There were
no token denials or manual label changes.

The sixth batch used the same three-node profile on fresh guests. They
rebooted from 2 GiB during package staging to 512 MiB before deployment.
After creating the missing private build directory, the PGO build passed.
Both reverse patches, 3,393 source inputs and the running API and worker
digests matched. Linux tests passed on the first run for projection (8),
NFS (13) and subPath (19). Each of the four individual v1.37.3 selections
had one passing JUnit case with driver and exact checker exit codes zero,
one worker and seed 137003.

| Step | ID | TCP | Root mount ID | Time between first absent and restored bind samples |
| --- | --- | --- | --- | --- |
| E119 | 2343 | v3 | 284 | 925 ms |
| E120 | 2406 | v4.0 | 287 | 816 ms |

The skeleton provider ran the stock privileged HostExec helper. The
sampler saw `umount --lazy` directly in 2343 and missed the short-lived
process in 2406. Both timelines show the actual bind disappear before
`crictl stop` and the base mount survive. Linux reused the bind IDs.
Containerd confirmed each stop. The bind returned, each container
restarted once with a different ID and worker PID 1608 stayed up.
Both UID directories and all their mounts disappeared on deletion.

The local SSH provider repeated 2355 and 2418 successfully. Real worker
restarts changed PID 1608 to 5406 to 7074. Heartbeats resumed and no UID
mounts remained. No extra credit. Final checks found no workload
containers, Pod entries, grants or NFS mounts. All owned guests, disks,
ports, switch, tunnel, credentials and temporary builds were removed.
All 313 evidence files verified and earlier manifests remained intact.

**NFS results through batch six.** All 104 planned IDs ran. 102 passed including
all 49 P0s. 1073 and 1074 failed. None skipped or remain unrun. The 125
execution records include 102 first passes, 13 failures, seven repeats
including controls 2328, 2391 and 2577, two unverified results and one
incomplete run. Only 2343 and 2406 add credit in this follow-up.

| Linux amd64 | SHA-256 |
| --- | --- |
| e07c63a3 tar.gz | `9c489fdceb94ea124be196deaa2e0a5c0be05a823a38118f8924d9d16b40f218` |
| sources.sha256 | `bd1680e868260692cd1e85d4e6839a7bfa1e9f90728ce3ec083745b6fa844c85` |
| PGO ×64 | `b3141023a67cf353b2801daf1b8f0281bb585842d97c13776fe104e5162c893e` |
| evidence/attempts.csv | `0a6bfabd5556e68daecbec12558aa0e8c07e4b7155ba2c678d77c34505005771` |
| evidence/index.json | `4067824d2b6c856ad608622f1e1e56872643688de3d78ef231faaaec63b15236` |
| evidence/attestations.json | `73f295422eacec5e08fbbb66941efc8d605daa0f8c15349ffb0af48d869d3ade` |
| SHA256SUMS | `6f804d08926c492d1569b009aab8bd828cae8fdabf5fe70e3573fad536053d0d` |

**Outage investigation on `eb0a37fa`.** The stock tests refer to
[Kubernetes issue 31272](https://github.com/kubernetes/kubernetes/issues/31272).
They stop nfsd, request deletion immediately and expect an error. If the
API accepts deletion, the helper waits up to five minutes for the Pod
to disappear. The next SSH checks require both the Pod UID directory
and a mount under `volumes/kubernetes.io~nfs` before restarting nfsd.
The actual native target is `nfs-volumes/nfs-vol/mount` under the UID.
A delay in API deletion alone would still fail the host checks.

In v1.37.3 the kubelet waits for unmount and volume path cleanup in
`SyncTerminatedPod` before reporting completion. The Linux NFS plugin's
cleanup checks the path with `os.Stat` before attempting unmount. That
lookup can require the server even after the application exits.
The litek8s worker retries removal until the runtime inventory has
neither a workload nor a sandbox for that UID. It then checks the local
mount table and detaches the verified target with
[`MNT_DETACH`](https://man7.org/linux/man-pages/man2/umount.2.html).
Disappearance from the mount table does not prove that all pending
writes reached the server. The API acknowledgement follows the cleanup
attempt. A failed local detach can be retried by the orphan sweep, so
the runs below check host state independently of the API.

The seventh batch used three disposable Fedora 45 KVM nodes with the
same small-host profile, enforcing SELinux, containerd 2.4.3,
`--node-dir=/var/lib/kubelet` and `--disable-csi`. The stock v1.37.3
driver ran one ID at a time with local SSH, seed 137003 and one test
worker. Each JUnit contained just the selected case. Both driver and
checker returned 1 at the expected-error assertion in `kubelet.go:424`.
Neither test reached the SSH checks or server restart. Both used the
supplied volume/nfs:1.6.0 server and hard TCP v3 mounts of /exports.

Seconds from the first observed deletion event, one run each. Sampling
and clock differences limit precision. All four clients had 30 seconds
of grace and exited with code 137.

| Client | Task exit | Mount gone | UID gone | API deleted | Server back |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1073 active | 30.35 | 31.80 | 31.80 | 31.81 | Still down |
| 1074 sleeping | 30.90 | 31.86 | 31.90 | 31.88 | Still down |
| Active control | 30.16 | 31.56 | 31.60 | 31.58 | 47.96 |
| fsync control | 42.06 | 43.17 | 43.21 | 43.19 | 40.84 |

In 1073, cat waited in `nfs3_proc_getattr` and `rpc_wait_bit_killable`
until the runtime killed the container. The sleeper showed no NFS wait.
Repeating the active loop with 7.28 seconds of outage before deletion
put it in the same wait before shutdown. Cleanup still preceded recovery.

In a separate control, dd wrote 11 bytes to a previously opened file
and waited in `nfs_file_fsync`. The shell stayed in `nfs_file_flush`
with SIGKILL pending. StopContainer was canceled around 35 seconds.
After the listener returned, the task exited and removal succeeded at
42.42 seconds. This demonstrates a real wait before detach, without
establishing write durability or a five-minute timeout. All 291 checks
of an unrelated Pod passed. Neither control earns credit. Keep prompt
cleanup and both cases open. The 127 attempts now include 15 failures.
The original 104 IDs still have 102 passes, including all 49 P0s.

All 3,397 inputs and both reverse patches verified. An interruption
left the Linux Cargo exit status unknown. The original compiler
completed and the linked artifact, release copy, API and all worker
binaries matched. No build or test was duplicated. All owned guests,
grants, mounts, disks, credentials and networking were removed. All
283 retained evidence files verified.

| Linux amd64 | SHA-256 |
| --- | --- |
| eb0a37fa tar.gz | `9c31301d2bc1bc56315354fe572c4a9d95d8baf4840a669bec2a99cff403d754` |
| sources.sha256 | `6d2b9b086be6d859b9eb7978993ac07ce7ed621b3de5466ed95e3ae75cba7d77` |
| PGO | `0bf29ae2e7bdbb7d1a9c768a66ac7d83f78225566a8009226d3c61cdd7cf03be` |
| evidence/attempts.csv | `fa9d9c4eb993d2d8c9a6f9b30dee9171fc6996927734dfe351ca37b0d15f9d8d` |
| evidence/timings.csv | `3d58140d6a86b4e83c36ac48469d6b1684dc3768c47bf9eb31d49af6e6836ae8` |
| SHA256SUMS | `d48d053235d7834ee8ef8d699abdd98dc528a699b546628aedf7ad9c598b4b85` |

### Native local PV replay on Fedora KVM · 2026-12-30

The [45 original cases](../../compat/nonconformance-local-media-v1.37.3.csv)
now have **44 attempted, 39 newly verified passes (30 P0), five failures,
zero skips and one unrun**. The [47 attempts](../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
include the Ubuntu 2027 timeout on `726aed8f` and interrupted 2020 and 2022
attempts without final JUnit. Fresh Fedora guests passed all three. Replaying
the exact catalog checker reproduced all 17 completed report exits.

The unmodified v1.37.3 driver used provider local, one test process and seed
137003. Each worker had a dedicated 1 GiB scratch disk at `/tmp`. Match the
bound claim namespace, PV UID, node, upstream loop file, disk sequence and
capacity before [registration](../local-volumes.md#dedicated-local-devices-on-linux).
Verify blank media before authorizing ext4 and leave Block untouched.
On Fedora Cloud 45 with enforcing SELinux, container-selinux 2.251.0 and
crun 1.29.1, `eb0a37fa` verified the requested mount label and rejected
conflicting labels. Both builds passed 42 focused checks and five guest tests.
The running agent and API matched the staged executable.

| Outcome | IDs and observations |
| --- | --- |
| Raw · 10 passes | 2015, 2020, 2022, 2025–2027, 2595–2596, 2600–2601. The worker PID changed from 1190 to 2935 with the API still running. The same Pod read back its bytes. The mode mismatch produced FailedMount. The unused device was absent inside the container. |
| Blank filesystem · 29 passes | 2028–2032, 2034–2043, 2046–2049, 2054, 2059, 2061, 2609–2615. Observed the assigned UUID, same-Pod readback after restart, group changes and concurrent mounts. Cases 2042 and 2043 restarted twice then stabilized. Cases 2020 and 2059 check mode and startup. Write denial has separate local controls. |
| Failed · 5 | 2013 and 2014 require kubelet device symlinks before stopping the worker. 2044 and 2045 found ext4 but lacked the expected volume-subpaths entries. 2033 timed out before detaching the target. Verify actual per-Pod publication paths and teardown before retrying these disruption checks. |
| Unrun · 1 | 2585 supplies a mounted directory and nominal 2 GiB allocation over a 20 MiB loop. Reconcile the real size and mount authority before attempting growth. Direct-device growth controls receive no credit. |

Private Fedora evidence in `litek8s-726aed8f.uDOyWGcM/evidence` retains
the exact names, build and image records, reports and teardown logs.
The 463-file audit passed. The interrupted cluster allowed offline verification
only. Final checks found no owned guests, disks, keys, tunnels or mirrors.


### Local PV cleanup during worker outages · 2026-12-31

On `479279bc`, **43 of the 45 original local cases passed, including all
34 P0 cases**. Of the 44 attempted, four passed for the first time and
39 repeated earlier passes. One failed, none skipped and 2585 stayed
unrun. The [case ledger](../../compat/nonconformance-local-media-v1.37.3.csv)
keeps each first pass. The [attempt log](../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
retains all 47 earlier attempts and 56 from this run.

| Cases | Observations |
| --- | --- |
| 2013 and 2014 · H01 → E121 | The Pod link pointed to the assigned loop and the global record matched the device and Pod UID. Both survived the worker stop and cleared after restart. The independent check verified the record contents because the upstream find command only checks its exit status before deletion. |
| 2044 and 2045 · H01 → E124 | The full ext4 mount and the Pod's local subPath bind were visible while the worker was stopped. Both disappeared after restart. |
| 39 repeats | The remaining E121–E125 cases passed again. Cases 2015 and 2054 read their original data after the worker PID changed. Cases 2029–2032 produced the expected subPath configuration errors. |
| 2033 · failed | Upstream found and detached the bind. The main mount remained. After 12 retries the stop through `crictl` failed at `test/e2e/storage/testsuites/subpath.go:1154`. Both driver and checker exited 1. Direct crun exposes no CRI endpoint and the guest lacked `crictl`. Retry when registered local media can use a real CRI runtime. |
| 2585 · unrun | Retain the mounted-directory restriction and require proof of the advertised capacity before expansion. |

The API stayed available in all four deletion tests. Both forced deletions
completed during the outage. The two graceful requests began while stopped
and completed after restart with a 30-second grace period. A separate crun
control detached a bind, observed its absence, stopped only the reader and
verified a new container and PID, a restored bind and the original marker
in the same Pod on the same disk. The kernel reused the mount ID. This
control earns no upstream credit.

Use the [local plan extract](13a-local-media-plan-v1.37.3.csv) and
[fixture settings](13a-local-media-fixtures-v1.37.3.csv) with the
[registration guide](../local-volumes.md#dedicated-local-devices-on-linux).
The extracts cover the 43 credited cases. Use the complete plan for
`--plan`. Three isolated Fedora 45 KVM clusters each had three 1-vCPU,
512 MiB nodes with 8 GiB OS and data disks and a dedicated 1 GiB scratch
disk at `/tmp`. The bundled WireGuard fixture used enforcing SELinux,
crun 1.29.1 and separate Ubuntu drivers running unmodified v1.37.3,
provider local, seed 137003 and one test process. The locked musl debug
build matched the Mac archive and all 355 source files. All 45 distinct
focused tests and five scratch tests passed.

The observer sampled 56 PVs, including 43 matching ext4 UUIDs and full
mounts, 11 raw publications and two mismatch or unused controls. No raw
device showed ext4. Editing the private launcher's memory check mid-run
caused exit 127 after green JUnit and checker results for 2015, 2029–2032
and 2609–2615. The ledger marks these 12 attempts unverified. Fresh drivers
and new PVs passed all 12. All 15 checker replays matched. All nine nodes
passed cleanup before destruction. No owned guests, loops, mounts, mappings,
keys, tunnels or listeners remained.

Private Fedora evidence under `litek8s-media2.bBLVbp9o/evidence` includes
`attempts.jsonl`, `outages.jsonl`, `publications.jsonl`, `binaries`,
`inputs.sha256` and `mirror-check` for the image digests. The SHA-256 of
the 496-file checksum manifest is
`8c0055f6968fe62186406029a19b3ca8edb2c6edaff08cd6b17a8b1f3bf9588a`.

### Native iSCSI verification

On 2026-12-31 all **61 original cases passed, including all 39 P0 cases**.
The earlier Pending claims and the separate pre-attached SELinux results
for 1997–2000 remain in the record. None of the 61 had a previous live
pass or P0 failure. All 159 CI observations per case were unspecified.
The [case ledger](../../compat/nonconformance-iscsi-v1.37.3.csv) preserves
first-pass revisions across platforms. The [attempt log](../../compat/nonconformance-iscsi-attempts-v1.37.3.csv)
starts with 69 arm64 results. They include 61 first passes, four repeats,
two failures and two unverified results. Nothing was skipped or left unrun.

| Step | Cases | What ran |
| --- | ---: | --- |
| E126 | 46 | Inline 1955 and 1957, then static 1994 and 1996, kept the stock filesystem across injector and reader sessions. Checked file sizes, checksums, execution, concurrent access, subPaths, mode rejection and unused claims. |
| E127 | 5 | 1972 used a raw device. 1965 and 1967 shared it. 1970 emitted FailedMount and 1971 ran without mapping. No raw formatting. |
| E128 | 3 | 1958 and 1959 removed the Pod link and global record after deletion during the outage. 1960 read the seeded data after restart. Verified the actual record because upstream only checks the initial find exit code. |
| E129 | 5 | 1950, 1951, 1989 and 1990 removed both mounts after the worker returned. 2001 read back the original bytes. |
| E130 | 2 | 1939 and 1978 used real crictl stops. The original labeled parent stayed mounted. Unique subPath mount IDs changed from 2147486553 to 2147486884 and from 2147485842 to 2147486173 respectively. Both containers restarted in the same Pod. |

Use the [plan extract](13a-iscsi-plan-v1.37.3.csv),
[fixtures](13a-iscsi-fixtures-v1.37.3.csv) and
[worker guide](../runtime-integrations.md#native-iscsi-on-linux).
The matching v1.37.3 driver ran one process with seed 137003 on a fresh
Ubuntu arm64 VM per selection. 20 reports reproduced their checker results.
Check live JUnit with DryRun=false, both exits, actual backing and cleanup.
The local provider used SSH and a separate agent aliased as kubelet.service.
The API stayed at PID 1239 while the worker changed from 1278 through
eight restarts to 29277. Other runs used skeleton.

* The Ubuntu worker first rejected the injector's requested SELinux level
  in 1955 and 1957. Both attempts failed before data assertions. Enforcing
  Fedora 45 with container-selinux 2.251.0 resolved the prerequisite.
* In 2008 a temporary bind exposing the real Pod directory for E128 also
  mirrored a filesystem mount outside the worker root. The worker correctly
  refused sharing. Removed the fixture mirror while preserving mount 457.
  Credit comes from a clean repeat. The first green 1939 lacked an independent
  detach trace. Only the traced retry counts.
* On `5b3aaf44` crun 1.29.1 earned 58 first passes. On `3458bfb1` crun added
  2008 and repeated 1955, 1957, 1972 and 2006. Containerd 2.3.5 with runtime
  CNI, runc 1.5.2 and crictl 1.37.0 added 1939 and 1978. CRI used a fresh
  node directory to initialize the runtime profile before moving the stopped,
  empty worker to /var/lib/kubelet. The container bind lacked the worker's
  nosuid and nodev flags. Use direct crun when these are required.

These Linux arm64 results used private QEMU/HVF networks on the Mac.
Direct SSH from the Mac to the Fedora host was denied during this run.
Each of four Fedora clusters had three
1-vCPU, 512 MiB guests with 8 GiB OS and data disks. Verified the running
executable and shim. The stock privileged volume/iscsi:2.7 target supplied
a 126877696-byte ext2 LUN behind loopback-only access. Checked its LIO
mapping, IQN, LUN, file size and UUID before installing each scoped grant
and manual TCP node record. Used iscsi-initiator-utils 6.2.1.12, iscsid,
iscsi_tcp and udev. No external storage was involved.

An independent Ubuntu target and initiator used two 64 MiB scratch LUNs.
A durable marker survived logout and login. Five Pods shared session 7.
After three deletions and a worker restart from PID 2928 to 4380 the two
remaining Pods kept their UIDs and container IDs, read the original data
and could not write. The raw bytes survived a new session. A foreign
session remained connected after the Pod was rejected. These controls
earn no upstream credit. Verified cleanup before destroying the guests,
including all owned sessions, mappings, grants, targets, disks and tunnels.

| Linux arm64 input | SHA-256 |
| --- | --- |
| Fedora Cloud 45-1.4 | `1632acc8bc14d45b6c9596a0acc71b070d3748d1abdcf1a519be5c983bb0286c` |
| Ubuntu 24.04 | `988fa609ca9078ab9374d7574adb0c86ff108340a1afd24e1131018dcf9fb6c5` |
| v1.37.3 test archive | `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da` |
| kubectl | `da160b41491cc5c5e575d78bb665810fb900f70fad666d834094b24ec56d304f` |
| Target on crun | `cfa45170d9fede9404dce92532bceb66155b3bafda45d2e13532d3781f5ebdac` |
| Target on containerd | `618c8a744485351dd18e3394b62dc2e7d1dfe3d974a5015e15bb606c811725d8` |
| Shim | `a27ebb2b12cde9866ff7a82c0cd5b084833e7a9308ba3d9a0f36acb8429f3120` |

The attempt ledger records the locked musl debug binary and JUnit digests.
Private reports, publication traces, controls and teardown logs are under
`target/spec13a/iscsi-tvppfpaq`. The 306-file checksum manifest hashes to
`8b556d831cb4bb113906f0fb8b267ce160706c1c064b449266cbddb3548787e7`.

#### Linux amd64 KVM repeat

All 61 cases passed again on the linked Fedora host. **Zero new credits.**
The Mac export matched all 3,997 Git entries at
`bb1442904276d4ca77d508a47a380ebbf2b99ff0`. Fedora verified all 3,981
regular files before and after testing. The locked musl debug build
passed 12 focused Linux tests. Four isolated Fedora 45 clusters used
enforcing SELinux, three 1-vCPU, 512 MiB nodes each and 8 GiB OS and data
disks. Fresh Ubuntu drivers ran the unmodified v1.37.3 binary with seed
137003 and one process. All 14 clean batches had DryRun=false and zero
driver, checker and cleanup exits. JUnit case time totalled 2,868.6 seconds.

* crun 1.29.1 ran 59 cases. Eight worker restarts changed PID 1346 to
  9491 while API PID 1365 stayed fixed. Cases 1970 and 2011 produced
  FailedMount. Neither 1971 nor 2012 logged in.
* In 1939 and 1978, crictl 1.37.0 stopped the container with timeout zero
  on containerd 2.4.3 and runc 1.6.1. Each container restarted in the
  same Pod. Root mount IDs 2147484930 and 2147485643 persisted. The
  subPath mounts disappeared and returned with IDs 2147485378 and
  2147486091, replacing 2147485046 and 2147485759 respectively.
* Observed 61 grants, 66 sessions, 62 filesystem roots with MCS labels
  and nosuid,nodev, 42 subPath mount IDs and nine raw Pod links. The stock
  ext2 LUN on `/dev/sda` (8:0) had 247808 sectors and UUID
  `4ce683c3-87a9-4823-a426-858283837a47`. Case 1972 wrote eight sectors
  in session 3 and read 32 additional sectors in session 4. Cases 1965
  and 1967 shared raw devices. No raw LUN was mounted.

An earlier 19-case inline batch passed upstream but failed cleanup. A busy
unmount preceded transport loss. An administrator verified ownership and
absence of device users before logging out session 22. The worker then
cleared its journal. All 19 ran cleanly in smaller batches, including 1941
alone. The trace cannot attribute the failure to a specific case.

The audit rechecked all 862 files and replayed the checker on three
excluded reports. All 23 cases passed the checker but remain unverified.
The 19 in `kvm-inline-path` needed manual cleanup. For 1955, 1957, 1994
and 1996 the driver exits were lost, so their fields are empty. An SSH
forwarding failure in `kvm-static-path` preceded JUnit generation. The
driver and checker exited 1 and cleanup exited 0. It adds no case row.
Across both architectures the 153 attempts comprise 61 first passes,
65 repeats, two failures and 25 unverified results.

The private Fedora reports are in `/var/tmp/lk-iscsi.HRkXlO9Z/evidence`.
The Mac export manifest and clean repeat CSV are under
`target/spec13a/iscsi-kvm-bb144290`. The run removed its guests, disks,
tunnels, credentials, grants, node records, targets and sessions.

| Linux amd64 artifact | SHA-256 |
| --- | --- |
| Git archive | `44e1b3e66bb4128390775ae0fd9fb961351f407dd4954222c554ba37b97d3779` |
| Fedora Cloud 45-1.4 | `50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0` |
| Ubuntu 24.04 | `04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94` |
| v1.37.3 test archive | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| kubectl | `9a1b55af2795b25dd288dbef62387db9b5530087ab918d28c6ad067f2e3cb07c` |
| Target on crun | `22e25030a78ba4add73bc84b42fa3ec547b172f3e5ef1b038a0ecb9a728cb9b7` |
| Target on containerd | `618c8a744485351dd18e3394b62dc2e7d1dfe3d974a5015e15bb606c811725d8` |
| Executable | `6e357b2adee375921c80199a383534f95856f091ed711372fe7e46ebddc1fe5a` |
| Shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| Clean repeats CSV | `306374f644c1ad68ded59bc8bc7ad9a6f4602d3a582f22027bf960f5ce5ce214` |
| 862-file manifest | `32680479d970ff854310b1cd952cc466c70150f66e37a90210abfde84b39819b` |

#### Cleanup after target loss

Revision `4c5682a8` allows logout of the exact recorded session after
transport loss. Publication still requires a live connection. Fedora
verified all 4,005 archive entries before and after testing. The locked
musl build passed all 13 focused tests. The isolated KVM guest used
Fedora Cloud 45-1.4, SELinux enforcing, crun 1.29.1, open-iscsi 6.2.1.12,
one vCPU, 512 MiB RAM and two 8 GiB disks. LIO was limited to loopback.

In two outage tests the guest removed the target before deleting the
raw block Pod. The live address and port disappeared. The boot ID,
session ID, inode and persistent portal still matched. Worker PID 1698
ran iscsiadm and cleared the session, journal, Pod references and mappings
while the target was absent. Cleanup took 4.463 seconds for session 2 in
`FREE` and 3.875 seconds for session 3 in `FAILED`. Session 4 closed normally.

Two replacement Pods read the original bytes. The device stayed at 8:16
while disk sequence numbers advanced from 9 to 10 to 11. An unrelated
session retained ID 1 and inode 32943 across 30 observations and seven
direct reads. This control verified the logout fix and earned no upstream
credit. It did not reproduce the earlier filesystem `EBUSY` overlap.
All guest resources were removed. Private evidence remains under
`/var/tmp/lk-iscsi.vdJO9QrE/evidence` on Fedora and
`target/spec13a/iscsi-loss-4c5682a8` on the Mac.

| Cleanup control | SHA-256 |
| --- | --- |
| Git archive | `4d3d3b7d51165629dc97ed2e6f48ccfe11f9fb5d958a39ee56df8da53ae2b459` |
| Running executable | `279a06cd0e52a0ff6b0a0e9178e6dcf46e078c28d759a1cc44d79f2408d3f88f` |
| Excluded attempts CSV | `e433445c3395bc440d1b4f7cedebccbe34ed9b4b5e5dbd5a0dfd424bf0c02e14` |
| 74-file manifest | `fb44e027404dbd44adc313802d0a1eee767c6e8928b3d2fe2849603f210ade74` |

### Native crun diagnostics and local subPath recovery

Case 2033 needs a real `crictl` stop after the test detaches the local
subPath bind. On `1fa9c9be`, three dedicated Linux workers passed all 15
authenticated kubelet checks and nine PodResources v1 calls. The CRI
runtime listed the container by Pod UID. However, `crictl` v1.37.0 also
called `ImageService/ImageFsInfo` before `ps` and `inspect`. Both commands
failed on all three nodes. The fixture stopped before running the upstream
test, so this control produced no JUnit result or campaign attempt.

The locked build matched all 365 archived source files. The binary SHA-256
was `5a4d11734655cebbe957539c385583c455967a496ffe12d837667bd464a1a82b`.
Private controls and teardown records remain in
`litek8s-2033.YUOzQFuw/evidence` on Fedora. All owned guests were removed.

On `607425c0` the worker answered image-service reads from its native
store. All 367 source files matched the Mac archive. Three focused Linux
tests, 39 CRI, image and PodResources checks and 15 authenticated proxy
checks passed. The fixture initially parsed the `crictl imagefsinfo` JSON
incorrectly. The evidence retains that error and the corrected controls.

**2033 passed on native crun.** [E131](13a-local-media-plan-v1.37.3.csv)
selected only 2033 using the [disruption fixture](13a-local-media-fixtures-v1.37.3.csv).
The unmodified Kubernetes v1.37.3 test ran with provider local, seed
137003 and one parallel worker. Driver, phase and checker exited 0.
JUnit recorded one pass in 40.34 seconds with no failures, skips or missing
cases. The [attempt log](../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
retains the build and JUnit hashes and both earlier failures.

Three Fedora 45 KVM workers used crun 1.29.1, enforcing SELinux and
`crictl` v1.37.0. On lk3, the assigned 20 MiB blank loop on dedicated
scratch (7:0, disk sequence 10) received ext4 UUID
`4154a1b7-b7fd-4365-86da-b33c4e6eae40`. The observer saw the subPath
detach, a real `crictl stop`, the bind return and a new Ready container
in the same Pod with one restart. The parent remained mounted. Both
processes saw directory inode 13. The directory was empty, so this run
only verifies directory identity. The earlier marker readback remains
a separate control.

The [case ledger](../../compat/nonconformance-local-media-v1.37.3.csv)
now has 44 passes out of 45, including all 34 P0 cases. This run added
one pass and did not replay the previous 43. Case 2585 remains unrun
pending proof of safe expansion on the same mounted device.

The private Fedora record `litek8s-cri.7vxhTxpP/evidence` retains the
fixture, checks, JUnit, recovery trace and teardown. All four VMs, loops,
mounts, mappings, registrations, overlays, keys, tunnel, mirror and hub
were removed. Both builds used the same shim.

| Artifact | SHA-256 |
| --- | --- |
| `607425c0` · git archive (.tar.gz) | `c051d37408cfbfe4694dc02acda3f7ea1a0f1bbb0d459bf8eba096dfbc8224d4` |
| `src/` · file contents in archive order | `3b6f2d47a6a15140481a547014bb307f96fe26dc62a600de1dd314c4bd512721` |
| crun shim | `9c4193d42a6dc7795d019744f8fd23a01086159333abe607a0ff9769057a8c87` |
| busybox:1.37.0-2 · repo digest | `690925c6f3493b235eb590113f8c481564dcd4f1962cf7d5b321f185980721ef` |
| agnhost:2.66.1 · repo digest | `6e2eef87d0dc77e070a7549bc5fdfa290c0fefe3359eb33c2ad1eda692fe66a4` |
| evidence/SHA256SUMS | `bef27497f77cc04b75b485971936218ce36e085ff8cde018ed01ec2be6fcbfb4` |

### Checkpoint

**1,755 litek8s candidates, 4 active reviews, 0 exclusions awaiting confirmation and 0 unclassified cases.**
Of 946 campaign passes, 113 overlap the 861 credited
[historical passes](../../compat/NONCONFORMANCE.md). Of the original
1,777 cases, 788 have new passes and 989 have scope decisions.
These figures span revisions. No full sweep ran.

| Original backlog | Cases |
| --- | ---: |
| New passes | 788 |
| Missing fixture or platform | 636 |
| Unsupported capability | 44 |
| Excluded combination | 168 |
| Optional feature disabled by default | 89 |
| Missing component | 37 |
| Legacy, unconditional skip or removed API | 15 |
| **Total** | **1,777** |

Of the 989 scope decisions, 985 remain confirmed. The 4 active reviews cover
1 native local PV case, 2 NFS cases and
[1011](#device-cleanup-under-partial-failure) pending an
independent reservation that survives force-deletion.

The earlier focused follow-up since `b8cc0401` added 17 candidates, one
bundled and 16 extended. On `b4085e4b` the locked build and all 350
selected Rust checks passed together. The historical counts matched
all 159 cached reports. These checks do not certify the release build.

| Route | With a pass | Without a pass | Total |
| --- | ---: | ---: | ---: |
| Bundled | 1,133 | 45 | 1,178 |
| Extended | 622 | 23 | 645 |
| Planned subtotal | 1,755 | 68 | 1,823 |
| Review | 0 | 921 | 921 |

Of 1,219 reopened cases, 408 have new passes (69 B, 1 B-scale, 2 E-DRA-CRI, 21 E-mock-hook, 2 E-mock-snapshot, 11 E-proxy-137, 1 E-proxy-restart, 6 E-proxy-zones, 29 E-SEL, 1 E-CSI-CRI, 4 E-CSI-restart, 28 E-local-restart, 8 E-NFS-restart, 4 E-iSCSI-restart, 11 E-SEL-metrics, 3 E-SEL-status, 102 native NFS, 44 native local, 61 native iSCSI).
Only 1011 remains under review among the 31 P0 failures. All 23 previously open B18
cases have verified bundled passes on `300eaf6d`.

**Next batch.** Recheck 1073 and 1074 if the upstream expectation changes or an actual client blocks runtime removal. Keep 1011 failed pending independent device ownership. On the release build repeat 1192 and 1193 for earlier instability and 992 and 994 after the DRA cleanup changes.
