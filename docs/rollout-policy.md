# Deployment rollout policies

Start the API server with `--enable-rollout-policy` to install the `RolloutPolicy` API and start its controller. Each policy applies to one Deployment in the same namespace. The Deployment references the policy with the `rollouts.litek8s.dev/policy` annotation.

```yaml
apiVersion: rollouts.litek8s.dev/v1alpha1
kind: RolloutPolicy
metadata:
  name: web
spec:
  deploymentName: web
  mode: Observe
```

```bash
kubectl apply -f rollout-policy.yaml
kubectl annotate deployment web rollouts.litek8s.dev/policy=web
kubectl get rolloutpolicy web -o yaml
kubectl describe deployment web
```

The policy uses the Deployment's current `observedGeneration`, progress deadline, and available, ready and updated replica counts. A ready rollout supplies a healthy baseline when there is at least one replica. The Deployment controller continues to manage progress deadlines, ReplicaSets, and surge and availability budgets.

Use `Observe` for workloads whose recovery is managed by Helm or a GitOps controller. This is the default mode. Set `mode: AutomaticRollback` to let litek8s restore the last recorded healthy Pod template after a failure. Keep a positive `revisionHistoryLimit` and a retained ReplicaSet for that healthy template. Status `NoKnownGood` means a baseline is missing or its ReplicaSet is gone. `RecoveryFailed` means the restored version could not be verified or the write was unsuccessful.

The policy saves rollback intent before changing the Deployment. It checks that the failed revision and Deployment UID are current and writes with a resource-version precondition. This preserves concurrent scale changes. A newer Pod template supersedes the intent. A restart resumes from policy status and verifies a restored template against Deployment status. The rollback changes the Pod template. Services, PVC contents, schema migrations and other objects follow the release tool and application recovery procedures.

## Optional metrics window

Set `spec.observation` to check a gauge from litek8s's built-in observations after all replicas become available.

```yaml
observation:
  windowSeconds: 60
  samplePeriodSeconds: 10
  maxSampleAgeSeconds: 30
  metric: container_memory_working_set_bytes
  comparison: AtMost
  threshold: 134217728
  onMissing: Inconclusive
```

Use `AtMost` or `AtLeast` and specify the threshold in the metric's native units. Every eligible series must pass. All desired replicas must be Ready, and each Ready Pod of the current ReplicaSet must have a finite, fresh sample for coverage. The controller uses `namespace` and `pod` labels and timestamps to scope the check to the revision's Pods. A check supports up to 128 Pods. The window can run for 1 to 3,600 seconds and sampling periods range from 1 to 60 seconds.

A threshold breach fails the rollout. Missing, stale or insufficient telemetry leaves its result `Inconclusive` by default. Set `onMissing: Fail` to explicitly allow missing telemetry to fail the rollout, including gaps in sampling after a restart. A change to the observation criteria resets the healthy baseline. Status contains the revision identities, window progress and failure reason. Events report transitions on the Deployment, and `litek8s_rollout_policies{phase="…"}` reports policy counts by phase.

## Check the application's own metrics

Annotate the Deployment Pod template with `rollouts.litek8s.dev/metrics: "true"` and declare exactly one TCP port named `metrics`. Serve Prometheus text at `GET /metrics` on the Pod's loopback interface. Set this observation under the policy's `spec` to tolerate up to 5% failed requests.

```yaml
observation:
  windowSeconds: 90
  metric: failed_total
  comparison: AtMost
  threshold: 0.05
  applicationMetrics:
    intervalSeconds: 30
    totalMetric: requests_total
    minimumRequests: 100
```

Omit `intervalSeconds` for 30 seconds or set 1–3600 independently for each application. Allow at least one full interval for a counter pair. This leaves the 10-second default for container metrics and the built-in gauge's `samplePeriodSeconds` unchanged. Counters must be unlabelled. The controller adds the per-Pod differences before dividing. For latency, use a histogram bucket as `metric`, its count as `totalMetric` and, for example, `bucketLe: "0.5"` to check the fraction above half a second. Only the `le` label is allowed. For an unlabelled gauge, omit the denominator and bucket.

Set `applicationMetrics.maxFailureRateIncrease: 0.02` to allow an increase of up to two percentage points over the last healthy window. This optional check applies to counter ratios and histogram tails with `AtMost`. The first healthy revision must pass the absolute threshold. Later revisions must satisfy both limits and meet `minimumRequests`. The policy keeps only the two counts in `status.lastHealthyCounts` alongside the revision identity. Changing the observation settings or replacing the Deployment resets that baseline. If a known revision lacks comparable counts, the verdict is `Inconclusive`. Rollback also needs a fresh healthy window. Too little traffic during recovery gives `RecoveryFailed`.

The node uses the current sandbox and refuses host networking, arbitrary URLs and redirects. Limits are 32 Pods per observation, 64 KiB per response and 100 selected series per Pod. A missing or ambiguous sample, a worker without the feature or too little traffic yields `Inconclusive` even with `onMissing: Fail`. Inspect `status.observation` for the counts and interval. Collection ends with the observation. No application series enter the container metrics store.

## Integration test

Run `HELM=/path/to/helm bench/rollout-policy-e2e.sh <isolated-kubeconfig>` with Helm v4.0.0, `kubectl` and Python 3. The isolated cluster needs a Ready node and `--enable-rollout-policy`. The fixture installs `nginx:1.28.0-alpine` with Helm and runs HTTP requests from `busybox:1.36.1` during a rolling upgrade. It then verifies Helm release rollback after a failed readiness check and litek8s template rollback after a bad image.

The fixture passed on an Ubuntu 24.04.5 aarch64 guest with Linux 6.8.0-147, crun 1.14.1, WAL storage, Helm v4.0.0 and kubectl v1.36.1. The healthy upgrade served 32 HTTP checks with one retry allowed per check and zero failed checks. The existing L2 cases for Deployment readiness, scaling, manual undo, progress deadlines and HTTP readiness also passed. The manually dispatched Kubernetes integrations workflow runs the fixture with pinned Helm and kubectl on an Ubuntu runner.
