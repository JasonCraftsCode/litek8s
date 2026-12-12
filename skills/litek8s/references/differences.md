# How litek8s differs from upstream Kubernetes

`/version` reports `v1.37.3+litek8s`. The bundled Linux ARM64 profile
with crun passed 462/462 Kubernetes v1.37.3 conformance cases.
See `litek8s://docs/CONFORMANCE.md` for tested configurations.

## Architecture

- The API, controllers, scheduler, DNS, service proxy and local node agent
  can run together. Persistence uses a standalone WAL, embedded Raft or
  optional external etcd.
- The bundled Linux runtime runs crun directly. Native macOS servers use
  Docker for development. Linux also supports an external CRI runtime.
- `kubectl top` reads the built-in resource metrics API unless an
  APIService takes it over.

## Differences and limitations

- **Authentication and RBAC**. Servers and new dev clusters use HTTPS and
  RBAC by default. Node authorization and NodeRestriction cover a subset
  of upstream. See `litek8s://docs/auth.md` for JWT configuration,
  certificates, revocation and worker enrollment.
- **Admission**: ValidatingAdmissionPolicy rules and webhook
  `matchConditions` are enforced (CEL). Writes the server makes itself
  (the controllers' pods, ReplicaSets, Jobs, ...) go through webhooks and
  policies too, as `system:kube-controller-manager`; webhooks get the
  request's real `userInfo`.
- **Events**: the kubelet's container events are recorded (Pulled,
  Created, Started, `Unhealthy` per probe failure, `Killing` before a
  liveness or startup restart, `BackOff` per crash-loop restart, `Failed`
  for pull errors), repeats counted on one Event. Differences: the
  `Unhealthy` message says what the probe checks (`HTTP GET on port
  8080/healthz failed or timed out`), not its output; readiness failures
  are not reported while a container that was never ready is still within
  `initialDelaySeconds + periodSeconds × failureThreshold`; nodes of
  earlier versions send no `Unhealthy`/`Killing`.
- **CRDs**: runtime CEL cost limits are not enforced (the static estimate
  at creation is); timezone arguments accept UTC and fixed offsets only;
  stored objects are not migrated between versions (as upstream).
- Metrics: no scraping of application `/metrics` endpoints, no recording
  rules, no subqueries.
- macOS (Docker runtime) cannot serve DNS over TCP on port 53 or hostPort
  bindings to the node address (historical v1.33 Docker run).
- hostPorts are not exposed on the host's localhost in dev clusters
  (NodePorts and LoadBalancer ports are).
- **NetworkPolicy** applies to the bundled crun and Docker backends.
  A Docker host without bridge filtering blocks isolated pods from
  starting. Check `litek8s://docs/networking.md` for policy exceptions.
- With bundled LoadBalancer forwarding, each participating server and node
  listens on their ports (like k3s's servicelb), status points at a node;
  `--disable-loadbalancer-ports` keeps only the NodePorts.

## Extras upstream does not have

- `litek8s dev`: many local clusters in one VM/sandbox, ~1-2 s each.
- Docker Engine API on the dev cluster, sharing the image store with pods.
- Built-in metrics (PromQL), log search over all pods including deleted
  ones, alerts with silences, AlertRule/AlertReceiver CRDs.
- `/litek8s/v1/memory`, `/litek8s/v1/cpu`, `/litek8s/v1/disk`: where a
  node's resources go.
- `litek8s ui`: terminal UI (cluster, Docker, observability).
