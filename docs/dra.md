# Dynamic Resource Allocation

litek8s serves `resource.k8s.io/v1` by default for DeviceClass, DeviceTaintRule, ResourceClaim, ResourceClaimTemplate, and ResourceSlice. The DRA scheduling profile for Linux with crun or a CDI-enabled CRI runtime also serves `resource.k8s.io/v1beta1`. At kubelet plugin registration, the agent prefers `v1.DRAPlugin` and also accepts drivers that advertise only `v1beta1.DRAPlugin`. This choice is independent of the ResourceClaim API version. The example workload uses the Kubernetes SIGs synthetic GPU driver and needs no physical GPU. [Kubernetes v1.33 DRA tutorial](https://v1-33.docs.kubernetes.io/docs/tutorials/cluster-management/install-use-dra/) · [Driver v0.1.0 release](https://github.com/kubernetes-sigs/dra-example-driver/releases/tag/v0.1.0)

## Enable and operate

New servers and eligible Linux nodes enable DRA automatically. Use `--enable-dra` to require it or keep it active on upgrades. Use `--disable-dra` to opt out on the server or a standalone agent. Set `--runtime=crun` or configure `--runtime=cri` with containerd and CDI enabled. Use a dedicated test cluster for the example. The driver uses the standard host directories `/var/lib/kubelet/plugins_registry`, `/var/lib/kubelet/plugins`, and `/var/run/cdi`. Protect these paths from ordinary workloads.

The driver publishes `ResourceSlice` inventory. A `DeviceClass` and the claim's selectors determine eligible devices. The built-in scheduler evaluates all claims against the same eligible node, records the allocation and Pod UID in each claim, and binds the Pod. A `ResourceClaimTemplate` creates a claim owned by its Pod. Containers receive CDI devices for their own `resources.claims` entries and request names. Driver pods, CDI specs, resource slices, and claim status can be inspected with the standard Kubernetes tools.

When a registered driver disappears, the server waits 30 seconds for it to return. On subsequent agent heartbeats it requests deletion of unchanged `ResourceSlice` objects controlled by that Node for that driver. Re-registration cancels pending cleanup. A new agent session starts with no pending deletions. Check for stale inventory after a disconnect or a server restart.

```sh
kubectl api-resources --api-group=resource.k8s.io
kubectl get resourceslices --field-selector spec.driver=gpu.example.com -o yaml
kubectl get deviceclasses
kubectl -n "$namespace" get resourceclaims -o yaml
kubectl -n "$namespace" describe pod "$pod"
```

The scheduler allocates devices from complete pool generations. A ResourceSlice can name a node or select nodes with a single term in `spec.nodeSelector`. A claim keeps the intersection of its devices' selectors. A node-local device or one with `bindsToNode: true` pins the claim to the selected node. Multiple Pods can reference a claim on matching nodes. Ordinary claims have exclusive access, including across nodes.

A monitoring workload can request `exactly.adminAccess: true` in a namespace labeled `resource.kubernetes.io/admin-access: "true"`. Administrative requests can select devices in use and leave them available to ordinary claims. The driver receives the administrative flag in the allocation result. Limit this label to trusted namespaces. The API checks it when admitting the claim or template and again when granting a new allocation. Removing it leaves existing grants in place.

A namespace quota such as `gold.deviceclass.resource.k8s.io/devices` limits devices requested from the `gold` class. The API charges the final request at creation, even before allocation. The charge lasts until the claim is removed. Each `All` request reserves 32 units against the quota.

The supported profile includes counts and `All` requests, CEL selectors over the driver, attributes and capacity, and opaque driver configuration. A version attribute is a semantic version, so selectors use `semver()` and `isGreaterThan` the way Kubernetes v1.33.13 does. A missing attribute domain reads as an empty map. Each new ResourceClaim allocation is limited to 32 devices, including devices already allocated to a claim the Pod reuses.

For new allocations, each request must tolerate every applicable `NoSchedule` or `NoExecute` taint on the device, including matching DeviceTaintRules. Use `Equal` for an exact key and value or `Exists` for any value. With `Exists`, omitting the key matches all keys. An omitted effect matches both effects. The allocator records each request’s tolerations with its devices. Requests with `tolerationSeconds` stay pending because the scheduler cannot enforce expiry.

Scheduling support does not extend to prioritized subrequests, device constraints, taint-based eviction, shared counters, or all-node or per-device inventory topology. A Pod using a claim goes through the built-in scheduler.

The API server keeps allocation and reservation state in the configured object store. The node agent writes `dra-claims.json` inside its node data directory before sending prepare RPCs. Preserve this file, the driver's state inside its plugin directory, and the CDI directory across restarts. After containers stop, the agent retries incomplete unprepare operations and confirms cleanup to the API. The last consumer releases the allocation. Named claims remain available for reuse, while Pod-owned claims are deleted.

The node blocks a replacement ResourceClaim with the same namespace and name but a different UID until the previous claim leaves its journal. This also applies after a restart or an interrupted cleanup.

Before recording a new preparation, the agent checks that all required uncached drivers are registered. A missing driver blocks preparation without creating a new cleanup record. If a prepare call might already have reached the driver, the agent keeps the record across restarts. In that case a completed or deleted Pod can stay protected until the driver reconnects and acknowledges cleanup. Drivers that the agent has yet to call do not block cleanup. Older journal entries count every listed driver as potentially prepared. Drain all device workloads before rolling back to an agent that cannot distinguish these states.

If one driver fails to release its devices, the agent continues cleanup for other drivers and claims. It records successful releases across restarts and retains protection until all required drivers acknowledge cleanup.

For rollback, stop creating device workloads and remove the consumers while the driver and both DRA flags are still active. Confirm that the claims have no allocation or reservations before deleting them. Remove the driver, templates, classes, and inventory, then restart with `--disable-dra`. Moving a claim's prepared devices to a replacement node requires a fresh allocation after the original node has completed cleanup.

## Live compatibility fixture

`bench/dra-e2e.sh` runs one scenario against both litek8s and stock Kubernetes **v1.33.13**. The default published image is `registry.k8s.io/dra-example-driver/dra-example-driver:v0.1.0` at digest `sha256:50358e27c213a483c23d15f1cd9ea47cf59ae706cbf7e6dc56d38db8fbf7ec05`. It is a Linux amd64 image. The fixture verifies one driver-published GPU, scheduling-time selection and allocation, contention between a named and a generated claim, CDI isolation between containers, kubelet or agent restart, API server restart, driver restart, unprepare calls, device reuse, and claim cleanup. It records the allocation, events, logs and API version under `DRA_ARTIFACTS` or a temporary directory.

Run the scenario sequentially on disposable clusters with matching kubectl, `jq`, a Linux worker named `lk2`, and enough time for image pulls and restarts. The upstream provisioner uses unmodified kubeadm, kubelet, kube-scheduler, kube-controller-manager, and kube-apiserver. The optional `SPEC12_ENABLE_DRA=1` sets the feature gate on all four components and serves `resource.k8s.io/v1beta1` explicitly.

```sh
export BENCH_WORK=/absolute/path/to/dra-upstream
SPEC12_ENABLE_DRA=1 bench/spec12-upstream.sh up
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-upstream.sh" bench/dra-e2e.sh upstream
bench/spec12-upstream.sh down
```

```sh
export BENCH_WORK=/absolute/path/to/dra-litek8s
export LITEK8S_BIN=/absolute/path/to/committed-linux-litek8s
bench/spec12-cluster.sh up
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" bench/dra-e2e.sh litek8s
bench/spec12-cluster.sh down
```

For functional validation on an arm64 host with the published image, set `BENCH_VM_ARCH=amd64 BENCH_VM_FUNCTIONAL_TCG=1` on each cluster's `up` command and supply an amd64 litek8s binary. Keep those guests out of benchmark and resource measurements. Set `DRA_WAIT_SECONDS` to allow for slower scheduling and pulls on those guests. Each cluster needs its own scratch directory.

### Native ARM64 driver image

The v0.1.0 tag resolves to upstream commit `e8df5dab8083da9337d71e49a6a4009e5c96bb9f`. Build the unmodified driver on a native Linux arm64 machine for native testing. The profile uses Go 1.23.6, the upstream `go.sum`, and a scratch runtime image. Keep the source and binary hashes and the published OCI digest with the run artifacts. Use the **same image digest** on both clusters. [Driver source](https://github.com/kubernetes-sigs/dra-example-driver/tree/e8df5dab8083da9337d71e49a6a4009e5c96bb9f) · [Go download checksums](https://go.dev/dl/)

Set `DRA_REPO` to a test registry repository both clusters can pull. The following builds the upstream plugin and publishes the image using Docker Buildx with BuildKit 0.13 or newer. Run it from a separate scratch directory.

```sh
set -eu
: "${DRA_REPO:?Registry repository for the native ARM64 image}"
test "$(uname -m)" = aarch64
revision=e8df5dab8083da9337d71e49a6a4009e5c96bb9f
work=$(mktemp -d)
git clone --depth 1 --branch v0.1.0 https://github.com/kubernetes-sigs/dra-example-driver.git "$work/source"
test "$(git -C "$work/source" rev-parse HEAD)" = "$revision"
curl -fsSL https://go.dev/dl/go1.23.6.linux-arm64.tar.gz -o "$work/go.tar.gz"
printf '%s  %s\n' 561c780e8f4a8955d32bf72e46af0b5ee5e0debe1e4633df9a03781878219202 "$work/go.tar.gz" | sha256sum -c -
tar -xzf "$work/go.tar.gz" -C "$work"
mkdir "$work/image"
(
  cd "$work/source"
  export GOTOOLCHAIN=local CGO_ENABLED=0 GOOS=linux GOARCH=arm64
  "$work/go/bin/go" mod download
  "$work/go/bin/go" mod verify
  "$work/go/bin/go" build -mod=readonly -trimpath -buildvcs=false -ldflags=-buildid= \
    -o "$work/image/dra-example-kubeletplugin" ./cmd/dra-example-kubeletplugin
)
git -C "$work/source" rev-parse HEAD >"$work/source-revision"
"$work/go/bin/go" version >"$work/go-version"
sha256sum "$work/source/go.sum" "$work/image/dra-example-kubeletplugin" >"$work/build.sha256"
cat >"$work/image/Dockerfile" <<'DOCKERFILE'
FROM scratch
LABEL org.opencontainers.image.source=https://github.com/kubernetes-sigs/dra-example-driver
LABEL org.opencontainers.image.revision=e8df5dab8083da9337d71e49a6a4009e5c96bb9f
COPY dra-example-kubeletplugin /usr/bin/dra-example-kubeletplugin
ENTRYPOINT ["/usr/bin/dra-example-kubeletplugin"]
DOCKERFILE
export SOURCE_DATE_EPOCH="$(git -C "$work/source" log -1 --format=%ct)"
docker buildx build --platform linux/arm64 --provenance=false --sbom=false \
  --build-arg SOURCE_DATE_EPOCH --metadata-file "$work/image.json" \
  --output "type=image,name=$DRA_REPO:v0.1.0-arm64,push=true,rewrite-timestamp=true" "$work/image"
export DRA_DRIVER_IMAGE="$DRA_REPO@$(jq -er '."containerimage.digest"' "$work/image.json")"
printf '%s\n' "$DRA_DRIVER_IMAGE" | tee "$work/driver-image"
```
