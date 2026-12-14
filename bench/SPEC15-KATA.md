# Spec 15 upstream Kata comparison

Run `spec15-kata.py` on a **disposable Linux amd64 KVM node** in the upstream Kubernetes fixture. The runner uses an existing kubeconfig and local CRI socket. It checks the fixture's recorded `kube-system` UID, the local host boot ID against the selected Node, and the client, server, kubelet, and runtime versions before creating uniquely named test resources. It deletes its own namespace and RuntimeClasses after the run.

## Reference versions

| Component | Pin and evidence |
| --- | --- |
| Kubernetes | `v1.37.3` on the server, node, and client. The [Spec 12 reference fixture](node/spec12-upstream/v1.37.3/README.md) pins the release artifacts. [Kubernetes release](https://github.com/kubernetes/kubernetes/releases/tag/v1.37.3) |
| Containerd | `v2.3.8`, with the fixture's normal runc default handler. [Containerd release](https://github.com/containerd/containerd/releases/tag/v2.3.8) |
| Kata | `4.4.0`, Rust shim, with embedded commit `3fa2b14eec026be731b345ca955eed4cdc74db26`. The published asset is `kata-static-4.4.0-amd64.tar.zst` with SHA-256 `ccbc0cbc591089d0c57012b78da64b23ef43e0bac0f869dc7bfebe8588c33986`. [Kata release assets](https://github.com/kata-containers/kata-containers/releases/expanded_assets/4.4.0) |
| Dragonball | The bundled litek8s VMM uses release tag commit `f9cbda4d235b345340bf461e4aaba8c89e841d8d`. The release-tag update changed two packaging workflows. The shim commit and tag use the same Dragonball, Rust runtime, shared libraries and Cargo lockfile. The runner records both commits, the shim digest, and each live guest's kernel release. [Kata shim commit](https://github.com/kata-containers/kata-containers/commit/3fa2b14eec026be731b345ca955eed4cdc74db26) · [Kata release tag commit](https://github.com/kata-containers/kata-containers/commit/f9cbda4d235b345340bf461e4aaba8c89e841d8d) |

Prepare the fixture with an IPv4 CNI and DNS, one schedulable KVM-capable node with room for two Kata guests, and the release Rust shim at `/opt/kata/runtime-rs/bin/containerd-shim-kata-v2`. Register `kata-dragonball` in the fixture's active containerd configuration. The `ConfigPath` must select Dragonball. The runner records the active configuration and guest kernel digests. [Kata installation and host prerequisites](https://github.com/kata-containers/kata-containers/blob/4.4.0/docs/installation.md) · [Kata containerd configuration](https://github.com/kata-containers/kata-containers/blob/4.4.0/docs/how-to/containerd-kata.md)

```toml
[plugins."io.containerd.cri.v1.runtime".containerd.runtimes.kata-dragonball]
  runtime_type = "io.containerd.kata.v2"
  runtime_path = "/opt/kata/runtime-rs/bin/containerd-shim-kata-v2"

[plugins."io.containerd.cri.v1.runtime".containerd.runtimes.kata-dragonball.options]
  ConfigPath = "/opt/kata/share/defaults/kata-containers/runtime-rs/configuration-dragonball.toml"
```

The release includes composable guest assets and its Dragonball configuration. If a fixture cannot start a guest using those assets, preserve the node's Kata and containerd errors. A corrected reference needs the same source revision, the Rust shim, its compatible guest assets, and the same live KVM and guest identity gates. Another VMM would be a separate comparison.

The fixture RuntimeClass uses Kata Deploy's Dragonball overhead of `250m` CPU and `130Mi` memory. The node charges the guest and shim against this budget in addition to the unchanged workload limits. [Pinned RuntimeClass template](https://github.com/kata-containers/kata-containers/blob/f9cbda4d235b345340bf461e4aaba8c89e841d8d/tools/packaging/kata-deploy/helm-chart/kata-deploy/templates/runtimeclasses.yaml) · [Kata sandbox overhead sizing](https://github.com/kata-containers/kata-containers/blob/f9cbda4d235b345340bf461e4aaba8c89e841d8d/docs/how-to/how-to-size-sandbox-overhead-runtime-rs.md)

## Run and retain evidence

On the prepared node, use Python 3.11 or newer, the matching `kubectl`, and the reference fixture's `crictl`. Supply the kubeconfig, context and previously recorded UID of the disposable fixture explicitly. For a matched workload comparison, pass the image digest used in the bundled workload to `--image`.

```bash
sudo bench/spec15-kata.py \
  --kubeconfig /path/to/reference.kubeconfig --context reference-fixture \
  --cluster-uid "$FIXTURE_KUBE_SYSTEM_UID" --node "$FIXTURE_KVM_NODE" \
  /var/lib/spec15-evidence/kata-dragonball
```

On the stock reference fixture with Calico, Local Path Provisioner and Metrics Server, pass `--network-policy`, `--storage-class` with the provisioner's StorageClass name, and `--metrics` to require those cases. They are recorded as skipped when the options are omitted.

The Pod sandbox gate matches the live Kubernetes Pod UID, namespace, name, and IP to CRI. It verifies the selected handler, then matches the CRI sandbox ID to the command line of the exact Rust shim executable. The shim must have a Dragonball `vmm_master` thread and a live KVM VM file descriptor. The two guests must report different boot IDs, shim identities, and sandbox IDs. An ordinary runc Pod must report the host boot ID. Retain `versions.json`, `results.json`, the captured Pod, CRI and process identities, and command and workload logs. [Kata per-sandbox shim creation](https://github.com/kata-containers/kata-containers/blob/4.4.0/src/runtime-rs/crates/shim/src/shim_start.rs) · [Dragonball VMM thread](https://github.com/kata-containers/kata-containers/blob/4.4.0/src/runtime-rs/crates/hypervisor/src/dragonball/vmm_instance.rs)

| Case | Gate |
| --- | --- |
| RuntimeClass | Missing class and conflicting selector reject admission. A configured class with a nonexistent handler emits `FailedCreatePodSandBox`. A working class applies its selector, toleration and overhead. |
| Guest identity and lifecycle | Two independent guests run an init container, native sidecar, and app with probes. Exercise disk and memory `emptyDir` and a read-only memory subpath. |
| Traffic and operations | Check ordinary-to-Kata and Kata-to-Kata Pod traffic, a DNS-named ClusterIP Service, and kubectl forwarding to the guest's loopback-only sidecar. |
| NetworkPolicy | With an enforcing CNI, verify selective blocking and restoration of Kata ingress while both guest identities stay live. |
| Projection and restart | Read projected ConfigMap, Secret and Downward API data. Rotate the ConfigMap and restart the app while retaining the guest and sandbox. Retain previous logs. |
| Deployment and cleanup | Recreate one Deployment Pod with a different UID and guest boot ID while the other guest stays live. Cleanup must remove the test sandboxes and terminate their shim processes. |
| Local storage and metrics | With the optional prerequisites selected, verify per-container CPU and memory metrics and preserve data on a node-local filesystem claim across Pod replacement with a fresh Kata guest. |

`results.json` reports passed, failed, skipped and blocked cases and lists surfaces outside this lane. The sidecar serves init data from the read-only memory volume. The separate
`memory-subpath` case checks the same data through a read-only subPath and
verifies that writes fail. Failures in this case or in guest loopback forwarding keep the overall exit code
nonzero while allowing independent projection, lifecycle and storage checks to run.
Additional controllers, attach and TTY variants still require their own checks. Shared guest placement is a litek8s extension.

## Reference run on 2026-12-14

The pinned configuration above ran on three Ubuntu 24.04.5 amd64 KVM nodes with
2 vCPUs and 4096 MiB each. The node kernel was `6.8.0-147-generic`. All five
observed Kata guests reported `6.18.62`. These are upstream reference results.
The bundled guest uses a separate kernel and image.

| Reference artifact | SHA-256 |
| --- | --- |
| Rust shim | `6ef23ba7894a272106454e76efffad7eabfce32f85f918ef58c98351b136547c` |
| Dragonball configuration | `bcd42e04118476f79a748bbfa9a516f4cb30c7fbaa3cac3fe1f2570769ef2906` |
| Guest kernel | `1d86fa735aab17bd6f83e0d13b805625943d80d0568399911a39d168f427782c` |
| Guest image | `fc35c58f5cb1be3a4ea96a7695306fffd81ab7878a8efdb4bbea204963af9726` |

The runner exited 1 with **10 passed, 2 failed, 0 blocked and 0 skipped**.

| Cases | Result |
| --- | --- |
| RuntimeClass, independent guests, Pod and Service networking with DNS, NetworkPolicy | Passed |
| Projection refresh, container restart, Deployment replacement, guest metrics, local PVC replacement, sandbox teardown | Passed |
| Memory-backed subPath | Failed. The init payload was present in guest tmpfs. The read-only subPath exposed an empty virtiofs directory. |
| Guest loopback forwarding | Failed. Both HTTP servers answered inside the guest. Containerd's connection from the node-side CNI namespace was refused. |

## Released upstream node tests

Use the existing pinned runner for separate upstream RuntimeClass API and scheduling diagnostics. The focus below selects ten released specs, including one serial case. The released tests use `test-handler` and their positive cases discover it by searching for `runtimes.test-handler` in `/etc/containerd/config.toml`. On a dedicated diagnostic fixture, configure that additional handler with the same Rust shim and Dragonball configuration on every node the tests can choose. A containerd drop-in alone does not satisfy this upstream discovery check. A one-shot test that exits before its guest identity can be sampled contributes evidence for its API assertions only. [Pinned RuntimeClass tests](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/runtimeclass.go) · [Pinned handler discovery](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/node/runtimeclass/runtimeclass.go)

```bash
KUBECONFIG=/path/to/reference.kubeconfig compat/conformance.sh \
  --version v1.37.3 --target spec15-kata-node-diagnostics --nodes 1 \
  --focus '\[sig-node\].*RuntimeClass' --out /var/lib/spec15-evidence/kata-upstream-node
```

Retain the resulting selection, JUnit and summary, including any skips. Use the unmodified full suite on the default bundled Linux profile for project conformance qualification. Keep the Kata diagnostic and identity-gated workflow reports as separate evidence. [Existing conformance runner](../compat/conformance-data/README.md)
