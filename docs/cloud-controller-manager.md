# External cloud controller manager

Set `--cloud-provider=external` on each litek8s API server to give an external cloud controller manager (CCM) ownership of node initialization. New litek8s Nodes register with `node.cloudprovider.kubernetes.io/uninitialized=true:NoSchedule`. The CCM sets `spec.providerID`, the instance and topology labels, and Node addresses, and removes the taint during initialization. Run the CCM with a toleration for the bootstrap taint so it can schedule before initialization finishes. Already registered Nodes retain their taints. [Kubernetes v1.33 CCM bootstrap](https://v1-33.docs.kubernetes.io/docs/tasks/administer-cluster/running-cloud-controller/)

Explicit addresses from `--node-ip` and `--node-ip-v6` are available to the CCM on the initial Node in the `alpha.kubernetes.io/provided-node-ip` annotation. When both addresses are supplied, the annotation lists IPv4 first, then IPv6, separated by a comma. The agent continues to report runtime status, refresh its OS and architecture labels, and renew its Lease. Reconnects and Lease expiry preserve the provider ID, cloud labels, addresses and conditions supplied by other controllers. During a CCM outage, initialized Nodes keep their provider state and newly registered Nodes keep the bootstrap taint until the CCM recovers.

| Setting | Default | External ownership |
| --- | --- | --- |
| `--cloud-provider` | `none` | `external` enables CCM node initialization. |
| `--pod-routes-owner` | `bundled` | `external` disables the litek8s WireGuard overlay. The external network must provide cross-node Pod reachability. The bundled Service dataplane still uses peer Node addresses for NodePort forwarding. Nodes with `NetworkUnavailable=True` receive the `node.kubernetes.io/network-unavailable:NoSchedule` taint until routes recover. |
| `--loadbalancer-owner` | `bundled` | `external` yields classless LoadBalancer reconciliation and direct Service-port listeners. NodePort and health check forwarding stay in the bundled dataplane. |

These settings can be used independently and are reported by `/litek8s/v1/integrations`. litek8s still assigns Pod CIDRs when a node joins. The route setting travels in the join response and its cache. Keep the same ownership settings on all API servers. Restart and rejoin agents when changing the route owner. Before handing existing nodes to an external route owner, drain and stop the agents, remove the old `litek8s-wg` interface and verify the replacement routes before bringing workloads back. An agent with an old WireGuard interface refuses to start in external route mode. Use `install agent --no-wireguard` on workers that lack the kernel module so the installer can check prerequisites before the first join.

To adopt already registered Nodes, verify each one maps to the intended provider instance before applying the initialization taint to it. The CCM initializes tainted Nodes. Plan the ownership change before creating LoadBalancer Services. For rollback, delete externally managed LoadBalancer Services while the CCM can still reach the provider, wait for their finalizers to clear, and verify provider resources are gone before restoring the bundled owner. [Service ownership](networking.md)

## Local Spec 12 qualification

The local fixture runs the published Hetzner Cloud CCM v1.37.0 image at the same pinned digest as the cloud profile. The local overlay runs CCM on the API guest's host network and sets `HCLOUD_ENDPOINT=http://127.0.0.1:18442/v1`. The test double binds only to that guest's loopback and accepts only the fixture's synthetic token. The CCM's HTTP and HTTPS proxy settings also point there. The double rejects proxy requests. Bootstrapping the guests and pulling the pinned controller and echo images require access to public artifact hosts. [Provider endpoint configuration](https://github.com/hetznercloud/hcloud-cloud-controller-manager/blob/v1.37.0/hcloud/cloud.go) · [Local fixture](../compat/fixtures/spec12/hetzner-ccm/check-local.py)

From the repository root, use the bundled [Spec 12 local VM harness](specs/12-workflow-baseline.md) and a Linux binary built from the candidate. Each run starts with fresh VMs and uses their dedicated kubeconfig and API UID. The local profile expects the harness's `lk1`, `lk2`, and `lk3` nodes on `192.168.77.81–83`.

```bash
export LITEK8S_BIN=/absolute/path/to/candidate-linux-litek8s
mkdir -p target
export BENCH_WORK="$(mktemp -d "$PWD/target/spec12-ccm-vms.XXXXXX")"
export SPEC12_BUNDLED_OPTIONS="--cloud-provider=external --pod-routes-owner=bundled --loadbalancer-owner=external"
bench/spec12-cluster.sh up
python3 compat/fixtures/spec12/hetzner-ccm/check-local.py --output "$BENCH_WORK/results"
bench/spec12-cluster.sh down
```

The runner verifies the bootstrap taint blocks echo scheduling, then checks CCM's provider IDs, instance type, region, zone, addresses, and taint removal. It checks that Node UIDs and Pod CIDRs survive initialization. The double records the Load Balancer's Service UID, server targets, and TCP NodePort destination. The runner requests `/hostname` from each configured target on the guest LAN and verifies the replies came from the echo Pods. It checks the provided-IP annotation on all three initial Nodes. With CCM stopped, it records a route controller condition on `lk2` and stops the agent until its Lease expires. It checks that the kubelet conditions become `Unknown` while the route condition remains intact. It restarts the agent and verifies fresh Lease renewal, unchanged cloud and route state, stable Service status, and restored NodePort traffic.

The runner deletes the workload namespace with CCM stopped and verifies that the namespace and its Service stay terminating. It restarts CCM while the provider double returns HTTP 503 for Load Balancer deletion. It waits for a provider deletion attempt and verifies that the Service still has its cleanup finalizer and the provider object still exists. Restoring deletion in the double lets CCM retry and remove the provider object by Service UID, then Kubernetes finishes deleting both the Service and the namespace. The results directory retains the rendered manifest, API snapshots, target responses, and provider and CCM logs. On failure, inspect those results before shutting down the guests. Use a fresh scratch directory for another run.

The synthetic ingress address is a status value. Traffic checks connect to the recorded guest NodePorts. This qualification covers the bundled Pod routes and Service dataplane, the published controller's API requests, and the double's provider state. Public ingress, provider health checks, real cloud resource cleanup, and external Pod route programming require separate evidence. The native replay below supplements the local run with strategic address-list replacement, preservation of unrelated finalizers, dry-run removal, and NodePort reuse.

Run the provider HTTP mock tests without guests:

```bash
python3 -m unittest discover -s compat/fixtures/spec12/hetzner-ccm
```

## Hetzner Cloud disposable profile

The fixture uses Hetzner Cloud CCM **v1.37.0** with the published `ccm.yaml` and pins both the release manifest checksum and the multi-architecture image digest. The provider lists this release for Kubernetes 1.33. It runs with cloud routes disabled, bundled WireGuard Pod routes, and Hetzner-managed classless LoadBalancers reached through the bundled NodePort proxy. [Provider release](https://github.com/hetznercloud/hcloud-cloud-controller-manager/releases/tag/v1.37.0) · [Provider version policy](https://github.com/hetznercloud/hcloud-cloud-controller-manager/blob/v1.37.0/docs/reference/version-policy.md)

Use a disposable Hetzner Cloud project with two IPv4 Linux servers in `fsn1`, one API server with a local node and one worker, plus quota for one `lb11` Load Balancer. Match `--node-name` to each server's Hetzner Cloud name. Use node IPv4 addresses reachable by the provider Load Balancer's public targets, and allow TCP NodePort traffic from the Load Balancer. Allow UDP 51820 between nodes, TCP 6443 from the worker and test client, and outbound access for the CCM and image pulls. The project needs a read/write API token delivered as `kube-system/hcloud` with key `token`.

Start the server with `--cloud-provider=external --pod-routes-owner=bundled --loadbalancer-owner=external` and `--runtime=crun`. Join the worker with `--runtime=crun` and the server's agent token. Leave WireGuard and the bundled Service dataplane enabled. The server and worker should report the uninitialized taint before the CCM is installed. A normal workload Pod should wait to schedule.

From the repository root, point kubectl at the dedicated disposable kubeconfig and render the CCM before applying it. Use an operator-provided token file with restricted permissions. Rendering only fetches the public release manifest.

```bash
fixture=compat/fixtures/spec12/hetzner-ccm
k() { kubectl --kubeconfig "${PIECE12_KUBECONFIG:?}" "$@"; }
bash "$fixture/render.sh" > "${PIECE12_OUTPUT:?}/ccm.yaml"
k -n kube-system create secret generic hcloud --from-file="token=${HCLOUD_TOKEN_FILE:?}"
k apply -f "$PIECE12_OUTPUT/ccm.yaml"
k -n kube-system rollout status deployment/hcloud-cloud-controller-manager --timeout=180s
k get nodes -o json
k apply -f "$fixture/workload.yaml"
k -n spec12-hetzner-ccm rollout status deployment/echo --timeout=180s
k -n spec12-hetzner-ccm get service echo -o json
```

Verify both Node IDs are `hcloud://` IDs for the intended servers. Record the instance type, topology labels, addresses, Pod CIDRs, and the absence of the bootstrap taint. Record the Service UID, NodePort, ingress IP, and `service.kubernetes.io/load-balancer-cleanup` finalizer. Request `http://<ingress-ip>/hostname` from outside the cluster and verify the echo response. The `fsn1` annotation in `workload.yaml` controls the Load Balancer location.

Scale the CCM Deployment to zero, wait for its Pod to exit, restart the worker agent, and verify the saved Node fields and taint removal survive. Check that the existing ingress IP still answers and its Service status stays stable. Delete `echo` with `--wait=false` during the outage. It should remain terminating with the cleanup finalizer. Scale the same CCM Deployment back to one, wait for it to become available, and wait for `service/echo` to disappear. In Hetzner Cloud, verify the Load Balancer identified by `hcloud-ccm/service-uid=<service-uid>` is gone. Delete the fixture namespace and remove the CCM resources and its Secret only after confirming provider cleanup. Tear down the disposable project resources last.

## Native comparison

Run [check-api.py](../compat/fixtures/spec12/hetzner-ccm/check-api.py) against a fresh loopback API for each build. It replays the v1.33.13 controller's Node update and strategic address patch, and the Service finalizer add, delete and recovery sequence. Use a synthetic test token file and an isolated `LITEK8S_HOME` for each litek8s process. A stock native `kube-apiserver` can run with disposable loopback etcd and its TLS CA. [Node controller](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cloud-provider/controllers/node/node_controller.go) · [Node patch helper](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/component-helpers/node/util/status.go) · [Service patch helper](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cloud-provider/service/helpers/helper.go)

Use the Spec 12 fixed reference `9957e58db63f89eb5461bc0b66014456870ce702` as the cumulative control. Use `c7b7fcb5398daf674e86fad18e55f5d0802703eb` with `--loadbalancer-owner=external` as the dependency-only control. Compare both with the Piece 12 candidate and stock Kubernetes `v1.33.13`. For performance, pair the same native release build profile against each control with `bench/perf-compare.sh --pairs 3 <sha>` and a worktree-local `CARGO_TARGET_DIR`. Check idle API process CPU and RSS with identical options and node counts, and time the CCM request sequence against the candidate and stock API. The local VM profile covers the Linux Pod dataplane and CCM process against the provider double. Use the disposable cloud profile for real provider convergence and resource cleanup.
