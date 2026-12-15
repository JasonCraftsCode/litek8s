# Limitations

Honest list; more in [skills/litek8s/references/differences.md](../skills/litek8s/references/differences.md).

- **Authentication and RBAC.** Servers and new dev clusters enforce RBAC
  and use HTTPS by default. Generated administrator credentials expire
  after seven days. The API supports structured JWT configuration, the
  legacy OIDC flags, static tokens and token review webhooks.
  Kubernetes HTTP Node authorization and NodeRestriction cover a subset
  of upstream. Revoking a client certificate blocks subsequent requests,
  but existing watches and upgraded streams may continue. Client CA
  rotation and [Raft peer mTLS](ha.md#embedded-raft-peer-credentials)
  require staged rollouts.
  Aggregated API identity forwarding requires verified backend TLS.
  [Authentication and RBAC](auth.md)
- API Priority and Fairness uses one seat per executing limited request, opportunistic seat lending and shuffle-sharded queues. See the [APF policy and compatibility notes](api-priority-and-fairness.md).
- APIs, flags and on-disk formats may change between 0.x releases without migration.
- Not every kubelet behavior: probe failure events say what was checked,
  not the probe's output; runtime CEL cost limits of CRD rules are
  not enforced (the estimate at creation is).
- NetworkPolicies are enforced on crun and Docker nodes alike; a Docker
  whose host cannot filter bridged traffic (no `br_netfilter`, a rootless
  Docker without a privileged host-network helper) keeps isolated pods
  from starting instead. Traffic from a node to its own pods (probes,
  NodePort and LoadBalancer relays, which run on the node or, with Docker,
  inside the pod) is always allowed, and pods with `NET_ADMIN` can forge
  source addresses on their node's bridge
  ([networking.md](networking.md#networkpolicies)).
- An image pulled with a pod's `imagePullSecrets` is then on the node for
  every pod, as with the kubelet's default (no
  `KubeletEnsureSecretPulledImages`). Enable [per-workload image grants](registries.md#authorize-pod-images) on each node to restrict cache use.
- `docker push` sends the one platform a tag holds (no indexes), and a
  pulled image whose original blobs are out of reach is pushed with a new
  image ID ([docker.md](docker.md#pushing-images)).
- Metrics cover containers, nodes and cluster state; application
  `/metrics` endpoints are not scraped (point a Prometheus at them).
- The macOS VM never returns memory to macOS once touched (a
  Virtualization.framework limit); litek8s keeps the guest small instead
  ([dev.md](dev.md#memory-on-macos)).
- macOS servers use Docker for pods and are meant for development; run
  real servers and nodes on Linux.
