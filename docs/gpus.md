# GPUs and other devices

Linux nodes can advertise devices directly from CDI specs or through a
Kubernetes v1beta1 device plugin. Direct CDI remains the default on crun.
See [Device plugins](#device-plugins) to enable registration on a node.

For ResourceClaims, see [Dynamic Resource Allocation](dra.md). The API
serves `resource.k8s.io/v1` by default. Scheduling claims requires
`--enable-dra` on the API servers and participating Linux nodes.

## Bundled CDI

A node with GPUs (or any other device a vendor describes with the
[Container Device Interface](https://github.com/cncf-tags/container-device-interface))
offers them to pods as extended resources, with no device plugin, operator or
DaemonSet: the node agent reads the node's CDI specs, advertises one unit per
device, and gives each container the devices it asked for. Linux nodes on the
crun runtime (servers and agents); not the Docker runtime of macOS servers.

### On the node

Install the vendor's driver and its CDI tool, and write the spec. NVIDIA:

```bash
# the driver, then the NVIDIA Container Toolkit (nvidia-ctk)
sudo nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml
nvidia-ctk cdi list        # nvidia.com/gpu=0, nvidia.com/gpu=1, nvidia.com/gpu=all, ...
```

AMD (`amd-ctk cdi generate`) and Intel write theirs the same way. Then
(re)start the node's litek8s (`sudo systemctl restart litek8s-agent`, or
`litek8s-server` on a server): it logs `2 nvidia.com/gpu device(s) from CDI
specs` and the Node shows them:

```console
$ kubectl describe node gpu1 | grep -A6 Capacity
Capacity:
  cpu:             16
  memory:          65536000Ki
  nvidia.com/gpu:  2
```

Every spec's `kind` (`nvidia.com/gpu`, `amd.com/gpu`, `intel.com/gpu`...)
becomes a resource with one unit per named device; `all` is not counted.
Specs are read from `/etc/cdi` and `/var/run/cdi` (later files win for a
device defined twice); `LITEK8S_CDI_SPEC_DIRS=/a:/b` in the service's
environment reads others instead, and an empty value turns CDI off.

### In a Pod

Ask in `limits`, as for any device plugin's resource:

```yaml
apiVersion: v1
kind: Pod
metadata:
  name: cuda-check
spec:
  restartPolicy: Never
  containers:
    - name: cuda
      image: nvcr.io/nvidia/cuda:12.6.3-base-ubuntu24.04
      command: ["nvidia-smi", "-L"]
      resources:
        limits:
          nvidia.com/gpu: 1
```

The scheduler puts the pod on a node with a free GPU (or reports
`Insufficient nvidia.com/gpu`, and preempts lower-priority pods for one).
On the node the container gets its devices' CDI edits: the device nodes
(allowed in its device cgroup), the driver's libraries mounted from the node,
the environment and the vendor's hooks (`nvidia-ctk hook ...`). Nothing in
the image has to know about litek8s.

- **Exclusive.** A device belongs to one pod at a time. Containers of a pod
  get disjoint devices; init containers reuse the pod's.
- **Sticky.** Which pod holds which device is kept in
  `<node dir>/cdi-allocations.json`, so restarting the agent hands every
  running pod the same devices; a pod's devices are free again when it is
  gone.
- **Read at container start.** The edits come from the specs as they are
  when the container starts, so regenerating the spec after a driver upgrade
  needs no restart; adding or removing devices does (the capacity is read
  at startup).

To keep other pods off GPU nodes, taint them (`gpu=true:NoSchedule`, in a
[cluster file](clusters.md#a-cluster-file) too) and tolerate the taint in
the GPU pods.

## Device plugins

Pass `--enable-device-plugins` to the `litek8s agent` or the
`litek8s apiserver` that runs the local node. For managed services, pass it
through `litek8s install agent` or `litek8s install server`. Apply it on each
node that runs a plugin. Device plugins require privileged Linux with
cgroup v2 and the crun or CRI runtime. CRI requires its usual endpoint and
network configuration, and CDI devices returned by plugins require CDI
support enabled in the CRI runtime. Install the vendor driver on the host.

The agent listens on `/var/lib/kubelet/device-plugins/kubelet.sock`. Run the
plugin as a trusted node service or a privileged DaemonSet with that
directory mounted at the standard path. The directory must be writable
only by its owner and the plugin must run as the agent's Unix UID. Reserve
it for one agent or kubelet and its plugins. The agent removes stale
plugin sockets at startup. A dedicated node can set `--device-plugin-dir`
to a different absolute host directory and mount it at the path the
plugin expects. The plugin serves its endpoint in the same directory and
registers with `v1beta1.Registration/Register`.

The plugin registers a qualified resource such as `vendor.example/gpu`.
Request a whole number of devices in the container's resource limits, with
the same request if specified. The agent handles resources from registered
plugins and resources it previously allocated and checkpointed. Other scalar
resources advertised on the Node are independent of device-plugin allocation.
Bundled CDI owns any kind it already advertises. For a plugin whose CDI
spec defines the same kind, pass `--device-plugin-resource vendor.example/gpu`
to give the plugin ownership of the resource count while leaving that
CDI spec available for Allocate responses. Repeat the flag for each such
kind. Drain devices in use before changing their provider.

- **Inventory.** `ListAndWatch` updates the Node's capacity with all
  reported devices and allocatable with the healthy ones. Disconnecting
  makes the resource unavailable for new allocations. Its last capacity
  remains for five minutes, then the resource is removed unless the plugin
  re-registers. A health change leaves already running containers alone.
- **Allocation.** Device IDs are exclusive across Pods and concurrently
  running containers. Ordinary init containers can lend their devices to
  later containers in the same Pod. If advertised, the agent uses the
  plugin's preferred allocation and calls its pre-start hook. Allocate
  responses can add environment variables, bind mounts, device mappings
  and permissions, runtime annotations, and fully qualified CDI names.
- **Restart.** The agent recreates `kubelet.sock` and removes stale plugin
  endpoints. A plugin can re-register when the registrar appears or when
  its own endpoint is removed. A checkpoint
  in `<node dir>/device-plugin-allocations.json` saves device IDs and the
  Allocate response by Pod UID and container. A running container keeps
  its devices. Starting it again requires a registered plugin reporting
  those IDs as healthy, and reuses the saved response. Keep the node data
  directory when restarting the agent.
- **Teardown.** After a Pod terminates or is deleted, the agent confirms
  its containers are stopped before releasing device IDs. For graceful Pod
  deletion, it retries failed cleanup before acknowledging deletion to
  the API server. The device plugin protocol has no deallocation RPC.
  Drain the node before disabling the feature or moving its allocations
  to another provider.

On a disposable Linux node running litek8s or Kubernetes v1.33.13, run
`bench/device-plugin-e2e.sh <isolated-kubeconfig> <node> <restart-command> [args...]`
as root. Use the default socket path and supply the appropriate agent or
kubelet restart command. The script uses Kubernetes' unmodified
`sample-device-plugin:1.7` image and checks allocation, contention, agent
and plugin restart, and device reuse after Pod deletion. It requires
`kubectl`, `jq`, and registry access for the sample and BusyBox images.
[Kubernetes device plugin API](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/kubelet/pkg/apis/deviceplugin/v1beta1/api.proto)

## Not supported

- Built-in time-slicing or sharing one advertised device ID across Pods.
  A vendor plugin can expose separate logical devices or MIG partitions
  as separate IDs.
- PodResources gRPC.
- Topology Manager placement (NUMA or NVLink affinity).
- GPU metrics: run NVIDIA's DCGM exporter and point a Prometheus at it.
