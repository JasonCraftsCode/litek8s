# Stock Kubernetes v1.37.3 reference fixture

Select this profile with `SPEC12_UPSTREAM_PROFILE=v1.37.3`. It uses the release
binaries and kubeadm defaults for Kubernetes feature gates, enabled APIs, and
kube-proxy. It boots three Ubuntu 24.04 Linux VMs and requires at least two
Ready, untainted, schedulable nodes. The network is IPv4 with Calico VXLAN and
Kubernetes NetworkPolicy. Local Path Provisioner supplies a default
`WaitForFirstConsumer` StorageClass with local volumes. Metrics Server uses the
kubelets' self-signed serving certificates over the private VM network.

## Provisioning a matched pair

Run from the repository root. Choose unused ports and use the same guest
architecture, CPU count, RAM, disk size, and base image for both fixtures.
`LITEK8S_BIN` is the absolute path to the unchanged baseline's Linux release
binary for that architecture. The bundled harness isolates its guest state
under `/var/lib/spec12` and sets the guest's `LITEK8S_HOME` there.

```bash
fixture=$(mktemp -d /tmp/lk-spec13.XXXXXX)
export BENCH_VM_ARCH=amd64 SPEC12_VM_MEM=4096 SPEC12_VM_CPUS=2 BENCH_DISK=32G BENCH_DATA_DISK=none
unset SPEC12_ENABLE_DRA
export SPEC12_UPSTREAM_PROFILE=v1.37.3

reference_config=$(
  BENCH_WORK="$fixture/reference" SPEC12_SSH_BASE=2900 SPEC12_API_PORT=17443 \
    BENCH_LAN_PORT=47800 bench/spec12-upstream.sh up
)
export PATH="$fixture/reference/spec12-upstream/bin:$PATH"
BENCH_WORK="$fixture/bundled" SPEC12_SSH_BASE=2450 SPEC12_API_PORT=26453 \
  BENCH_LAN_PORT=47860 LITEK8S_BIN="$LITEK8S_BIN" bench/spec12-cluster.sh up
bundled_config="$fixture/bundled/spec12.kubeconfig"
```

Use the explicit kubeconfig for each run and the verified v1.37.3 kubectl in
`$fixture/reference/spec12-upstream/bin/kubectl`. To ensure identical guest
images, populate each work directory's `images/` with a symlink to the same
read-only Ubuntu cloud image named `ubuntu-24.04-server-cloudimg-$BENCH_VM_ARCH.img`
and set `BENCH_IMAGE_SHA256` to that image's published checksum.

The reference writes the observed client and server versions to `versions.json`,
the node inventory to `nodes.json`, and the rendered add-ons to `addons.yaml`
under `$fixture/reference/spec12-upstream/`. Copy the evidence you need before
stopping the fixtures.

```bash
BENCH_WORK="$fixture/reference" bench/spec12-upstream.sh down
BENCH_WORK="$fixture/bundled" bench/spec12-cluster.sh down
```

The inherited VM harness uses KVM for amd64 on Linux and HVF for arm64 on Apple
silicon. Set `BENCH_VM_ARCH=arm64` for the latter and supply an arm64 bundled
binary. For amd64 functional runs without KVM, the harness provides
`BENCH_VM_FUNCTIONAL_TCG=1`. Software emulation can change timing and is
unsuitable for paired performance measurements.

## Release pins

| Component | Release and evidence |
| --- | --- |
| Kubernetes and kubeadm | v1.37.3, commit `f81a9c5f95912fd97b7c8aa4966301aeae84a253`. Guest Kubernetes DEBs use 1.37.3-1.1, with cri-tools 1.37.0-1.1 and kubernetes-cni 1.9.1-1.1 from the same minor's repository. The host kubectl uses the published binary and per-platform SHA-256. [Kubernetes release](https://github.com/kubernetes/kubernetes/releases/tag/v1.37.3) · [Debian package index](https://pkgs.k8s.io/core:/stable:/v1.37/deb/Packages.gz) · [kubectl downloads](https://dl.k8s.io/) |
| containerd and runc | containerd v2.3.8 with runc v1.5.3, the runc version used by this containerd release. The upstream compatibility matrix lists containerd 2.3 for Kubernetes 1.37. [Compatibility matrix](https://github.com/containerd/containerd.io/blob/main/content/releases.md#kubernetes-support) · [containerd release](https://github.com/containerd/containerd/releases/tag/v2.3.8) · [runc release](https://github.com/opencontainers/runc/releases/tag/v1.5.3) |
| CoreDNS, etcd, and pause | v1.14.6, 3.7.0-0, and 3.10.2 from the v1.37.3 kubeadm defaults. [Kubeadm constants](https://github.com/kubernetes/kubernetes/blob/v1.37.3/cmd/kubeadm/app/constants/constants.go) |
| Calico | v3.33.1 VXLAN manifest. Calico's 3.33 requirements list Kubernetes 1.37 and both Linux guest architectures. [Requirements](https://docs.tigera.io/calico/latest/getting-started/kubernetes/requirements) · [Calico release](https://github.com/projectcalico/calico/releases/tag/v3.33.1) |
| Metrics Server | v0.9.1 supports Kubernetes 1.34 and later. [Compatibility matrix](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/README.md#compatibility-matrix) · [Metrics Server release](https://github.com/kubernetes-sigs/metrics-server/releases/tag/v0.9.1) |
| Local Path Provisioner | v0.0.37 supports local volumes and documents Kubernetes 1.12 or later. Its busybox helper is 1.36.1. [Provisioner requirements and configuration](https://github.com/rancher/local-path-provisioner/blob/v0.0.37/README.md) · [Provisioner release](https://github.com/rancher/local-path-provisioner/releases/tag/v0.0.37) |

The fixture checks downloaded SHA-256 sums from [downloads.tsv](downloads.tsv)
before booting guests. [kubeadm-images.tsv](kubeadm-images.tsv) records the
registry index digests for the images selected by kubeadm. Each guest pulls
its kubeadm images by digest and assigns the stock release tags locally.
[kustomization.yaml](kustomization.yaml) records the add-on registry index
digests. Each index was checked for linux/amd64 and linux/arm64 manifests.

Provisioning requires the package mirrors and container registries to be
reachable from the appropriate host or guest. Docker Hub rate limits can
affect the storage helper and smoke workload. The fixture supplies local
per-node storage and IPv4 networking. Diagnostics requiring CSI storage, a
cloud load balancer, or IPv6 need a fixture with those capabilities. The
v1.37.3 VolumeAttributesClass conformance case exercises the API lifecycle
using a fake driver name. [VolumeAttributesClass test](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volumeattributesclass.go)
