# API Priority and Fairness

The API server loads `flowcontrol.apiserver.k8s.io/v1` FlowSchemas and
PriorityLevelConfigurations from the object store. It creates the Kubernetes
v1.33.13 default objects when bootstrapping a cluster. Each request uses the
first matching FlowSchema by increasing `matchingPrecedence`, with names
breaking ties. Subject rules use the authenticated or impersonated identity.
A resource rule with `clusterScope: true` can match a cluster-scoped request
or a collection request across all namespaces. To match a subresource, use
the full name such as `pods/status` or the wildcard `*`. A reference to a
missing or unusable priority level is skipped.

```sh
kubectl get flowschemas --sort-by=.spec.matchingPrecedence
kubectl get prioritylevelconfigurations
kubectl get --raw /metrics | grep '^litek8s_apf_'
```

Use `kubectl apply` to manage custom policy. Changes take effect independently
on each server as it applies the configuration from its local, Raft or etcd
store. A new request sees the policy already present in that server's store.
Changes to shares, `lendablePercent` or `borrowingLimitPercent` update seat
limits and preserve pending requests. Changing the limit response or queue
settings, replacing the policy object, or deleting a priority level rejects
its pending requests. Started requests keep their seats until they finish.
A stored FlowSchema change affects new admissions. The built-in `exempt` and
`catch-all` policies also have in-memory defaults if their objects are
missing. Their fixed specifications protect recovery access and a fallback
policy.

The controller updates each FlowSchema's `Dangling` condition when the
reference or its priority level changes. `True` means that the stored
priority level is missing or unusable. The in-memory recovery policies
remain available if their stored objects are missing.

## Seats and overload

Each server uses 64 seats to compute each level's nominal share, rounding up
per level. The sum of those nominal shares is the effective seat budget.
A limited request occupies one seat from dispatch through
handler execution. A native watch occupies a seat while building and
enqueueing its initial snapshot or replay. It releases the seat once the
live stream begins. Exec, attach, port-forward, pod logs and proxy streams
bypass admission. The default `exempt` policy covers `system:masters` and
probe requests.

Each level reserves its nominal seats less the number it can lend.
`lendablePercent` specifies the lendable fraction, rounded to the nearest
seat with halves rounded up. A limited level can use idle shared seats
above its nominal share, up to the additional seats calculated by rounding
`nominal seats × borrowingLimitPercent / 100` the same way. An explicit zero
caps the level at nominal. An omitted borrowing limit allows it to use any
available shared seats. When seats free up, eligible waiting levels below
nominal dispatch before levels already at or above nominal. Requests keep
their seats across a reduction in capacity and new dispatch respects the
updated limits as those seats return.

The protected seats in the default node, leader-election and controller
policies stay available when ordinary lists and watches borrow. The bundled
controllers and agent heartbeats write to the store directly. Agent join and
connect use their existing authentication and bypass APF. These paths share
the API runtime, CPU and storage with admitted requests.

A `Reject` priority level returns HTTP 429 when its seats are occupied.
A `Queue` level uses the FlowSchema name and the `ByUser` or `ByNamespace`
distinguisher to pick a shuffle-sharded hand of queues. It enqueues in the
shortest queue in that hand and dispatches FIFO within queues, rotating
among active queues. Waiting stops at the configured queue length, 1,024
waiting requests per priority level, 4,096 per server or the request's queue
deadline. Rejected requests receive HTTP 429 and `Retry-After: 1`. APF queues
requests before collecting their HTTP bodies and removes canceled waiters.
Queues are allocated as they receive waiters.

APF reports nominal seats, executing and queued requests, allocated queue
entry bytes, and rejection reasons at `/metrics`. The byte gauge covers
allocated slots in the queue buffers. Request headers, connections,
one-shot channels and response or watch buffers have separate costs.
Responses that pass through APF carry the matching object UIDs in
`X-Kubernetes-PF-FlowSchema-UID` and `X-Kubernetes-PF-PriorityLevel-UID` when
available. Use a non-privileged identity to measure a limited workload.

Use `apiserver_flowcontrol_nominal_limit_seats` with the `priority_level`
label to read each configured level's nominal allocation. When a level
is deleted, its sample disappears even if earlier requests are draining.
The existing `litek8s_apf_nominal_seats` metric remains available for
limited levels.

## Differences from upstream v1.33.13

- litek8s uses one seat per executing limited request and redistributes
  idle lendable seats as requests finish or configuration changes. Kubernetes
  accounts for estimated list work and write fan-out to active watches and
  periodically adjusts per-level limits using sampled and smoothed demand.
  Exempt requests in litek8s run unmetered. Any configured exempt nominal
  reservation contributes only its lendable share to the shared pool.
- Queue selection uses Kubernetes shuffle sharding. Dispatch uses round
  robin at one seat per request. Kubernetes uses virtual service time and
  request work estimates. An ordinary request can wait in the queue for
  one quarter of its deadline, measured from receipt. Watches have a
  ten-second queue limit. Queue rejection returns a fixed retry interval.
- Bootstrap stores the default objects at startup and during HA leader
  bootstrap. Continuous reconciliation of bootstrap specifications, upstream
  APF debug endpoints and full upstream metrics are outside this implementation.
- APF sees requests after authentication and authorization. The etcd
  authentication read barrier, intra-cluster RPCs and litek8s image and
  machine-report endpoints run outside its queue. Forwarded HA writes are
  admitted at each HTTP frontend they traverse. An aggregated watch releases
  its seat at delegation. Ordinary aggregated requests keep their seat through
  the backend response and share the request's deadline.
- Seat limits apply to watch initialization. Open watch connections and
  response buffers retain their usual resource costs.

[Kubernetes flowcontrol v1 types](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/api/flowcontrol/v1/types.go) ·
[Kubernetes APF controller](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/util/flowcontrol/apf_controller.go) ·
[Kubernetes request filter](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/server/filters/priority-and-fairness.go) ·
[Kubernetes matching rules](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/util/flowcontrol/rule.go) ·
[Kubernetes default policies](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/apis/flowcontrol/bootstrap/default.go)

## Paired saturation comparison

Use disposable clusters with the same CPU and memory budget. The fixture
creates an `apf-bench` namespace and its own priority level and FlowSchema.
Hot and peer callers have disjoint shuffle-sharding hands. Hot clients
saturate LIST and watch initialization. The peer caller lists the same
objects, while separate clients renew a five-second Lease and patch a
ConfigMap as `system:kube-controller-manager`. The fixture records statuses,
p99 for all requests and for successful requests, throughput, the longest
gap between successful Lease renewals, queue depth, and API-server RSS.
The queue-entry byte gauge is available on litek8s.

Run at least three paired trials, alternating order and keeping the fixture
client outside the API server VM. The `--shares` values below give three
nominal seats in the test level with stock bootstrap policies and the
default 600-seat upstream configuration. Confirm the reported nominal
seats before comparing latency and fairness.

```sh
bench/spec12-apf.py --target litek8s --kubeconfig "$LITEK8S_KUBECONFIG" --shares 9 > litek8s-apf.json
bench/spec12-apf.py --target upstream --kubeconfig "$UPSTREAM_KUBECONFIG" --shares 1 > upstream-apf.json
bench/spec12-apf.py --target base --kubeconfig "$BASE_KUBECONFIG" --shares 9 > base-apf.json
```

Use the Kubernetes v1.33.13 reference fixture in
[`bench/spec12-upstream.sh`](../bench/spec12-upstream.sh). The comparable
litek8s fixture is [`bench/spec12-cluster.sh`](../bench/spec12-cluster.sh).
The test uses an admin kubeconfig with an inline client certificate or
token and uses impersonation for traffic. The fixture removes the namespace
and policy after the trial. Check outcomes for overload on the hot flows,
progress on the peer flow, Lease gaps below five seconds and successful
controller writes. Use [`bench/perf-compare.sh`](../bench/perf-compare.sh)
for the normal unsaturated base-versus-candidate measurements.
