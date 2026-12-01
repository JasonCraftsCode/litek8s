#!/usr/bin/env bash
# Run against an isolated litek8s cluster with --enable-rollout-policy and
# at least one Ready node. Helm 4.0.0, kubectl, and Python 3 run on the host.
set -euo pipefail

if [[ $# != 1 || ! -f "$1" ]]; then
  echo "usage: HELM=/path/to/helm $0 <isolated-kubeconfig>" >&2
  exit 2
fi
KCFG="$1"
HELM="${HELM:-helm}"
NS="rollout-e2e-$RANDOM-$RANDOM"
WORK="$(mktemp -d)"
IMAGE=nginx:1.28.0-alpine
TRAFFIC_IMAGE=busybox:1.36.1
RELEASE=web

export XDG_CACHE_HOME="$WORK/cache" XDG_CONFIG_HOME="$WORK/config" XDG_DATA_HOME="$WORK/data"
export HELM_CACHE_HOME="$WORK/cache/helm" HELM_CONFIG_HOME="$WORK/config/helm" HELM_DATA_HOME="$WORK/data/helm"
k() { kubectl --kubeconfig "$KCFG" "$@"; }
kn() { k -n "$NS" "$@"; }
h() { "$HELM" --kubeconfig "$KCFG" --namespace "$NS" "$@"; }

created=false
cleanup() {
  local result="$?"
  if $created; then
    if [[ "$result" != 0 ]]; then
      kn get deployments,replicasets,pods,rolloutpolicies -o wide >&2 || true
      kn logs service-traffic --tail=30 >&2 || true
      kn get events >&2 || true
    fi
    k delete namespace "$NS" --wait=false >/dev/null || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

[[ "$(h version --template '{{.Version}}')" == v4.0.0 ]] || { echo "Helm v4.0.0 is required" >&2; exit 2; }
k get --raw /version | python3 -c 'import json, sys; assert "+litek8s" in json.load(sys.stdin)["gitVersion"]'
k get crd rolloutpolicies.rollouts.litek8s.dev >/dev/null
kubectl version --client
h version
echo "Workload image $IMAGE, HTTP traffic image $TRAFFIC_IMAGE"

k create namespace "$NS" >/dev/null
created=true
kn apply -f - <<'EOF'
apiVersion: rollouts.litek8s.dev/v1alpha1
kind: RolloutPolicy
metadata:
  name: web
spec:
  deploymentName: web
  mode: Observe
EOF

mkdir -p "$WORK/chart/templates"
cat >"$WORK/chart/Chart.yaml" <<'EOF'
apiVersion: v2
name: rollout-nginx
version: 0.1.0
EOF
cat >"$WORK/chart/values.yaml" <<EOF
image: $IMAGE
probePath: /
releaseValue: healthy
progressDeadlineSeconds: 120
workloadRevision: baseline
EOF
cat >"$WORK/chart/templates/web.yaml" <<'EOF'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
  annotations:
    rollouts.litek8s.dev/policy: web
spec:
  replicas: 2
  minReadySeconds: 2
  progressDeadlineSeconds: {{ .Values.progressDeadlineSeconds }}
  revisionHistoryLimit: 4
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxSurge: 1
      maxUnavailable: 0
  selector:
    matchLabels:
      app: web
  template:
    metadata:
      labels:
        app: web
      annotations:
        rollouts.litek8s.dev/fixture-revision: {{ .Values.workloadRevision | quote }}
    spec:
      containers:
      - name: nginx
        image: {{ .Values.image | quote }}
        ports:
        - containerPort: 80
        readinessProbe:
          httpGet:
            path: {{ .Values.probePath | quote }}
            port: 80
          periodSeconds: 2
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: release-config
data:
  value: {{ .Values.releaseValue | quote }}
---
apiVersion: v1
kind: Service
metadata:
  name: web
spec:
  selector:
    app: web
  ports:
  - port: 80
    targetPort: 80
EOF

echo "Install the healthy release and record its rollout baseline"
h install "$RELEASE" "$WORK/chart" --wait=watcher --timeout 3m
kn rollout status deployment/web --timeout=90s
kn wait --for=jsonpath='{.status.phase}'=Healthy rolloutpolicy/web --timeout=90s

echo "Run a successful rolling upgrade under HTTP traffic to the Service"
web_url="http://$(kn get service web -o jsonpath='{.spec.clusterIP}')/"
# The traffic Pod expands WEB_URL inside its own shell.
# shellcheck disable=SC2016
kn run service-traffic --image="$TRAFFIC_IMAGE" --restart=Never --env="WEB_URL=$web_url" --command -- sh -ec '
  until wget -q -T 2 -O /dev/null "$WEB_URL"; do sleep 1; done
  while :; do
    if wget -q -T 2 -O /dev/null "$WEB_URL" || wget -q -T 2 -O /dev/null "$WEB_URL"; then
      echo ok
    else
      echo failed
    fi
    sleep 0.2
  done
' >/dev/null
kn wait --for=condition=Ready pod/service-traffic --timeout=90s
kn exec service-traffic -- wget -q -T 4 -O /dev/null "$web_url"
request_counts() { kn logs service-traffic | awk '$0 == "ok" { ok++ } $0 == "failed" { failed++ } END { print ok+0, failed+0 }'; }
read -r before_ok before_failures <<<"$(request_counts)"
h upgrade "$RELEASE" "$WORK/chart" --wait=watcher --timeout 2m \
  --set-string workloadRevision=under-load --set-string releaseValue=healthy-update
kn rollout status deployment/web --timeout=90s
healthy_revision="$(kn get deployment web -o jsonpath='{.metadata.annotations.deployment\.kubernetes\.io/revision}')"
kn wait --for=jsonpath='{.status.currentRevision.revision}'="$healthy_revision" rolloutpolicy/web --timeout=90s
kn wait --for=jsonpath='{.status.phase}'=Healthy rolloutpolicy/web --timeout=90s
read -r after_ok after_failures <<<"$(request_counts)"
echo "HTTP probes before upgrade: $before_ok successful, $before_failures failed. After: $after_ok successful, $after_failures failed."
(( after_ok > before_ok && after_failures == before_failures ))
echo "Served $((after_ok - before_ok)) successful HTTP requests during the upgrade."

echo "Helm rolls back an update with a failing HTTP readiness probe"
if h upgrade "$RELEASE" "$WORK/chart" --reuse-values --rollback-on-failure --wait=watcher --timeout 60s \
  --set progressDeadlineSeconds=20 --set-string probePath=/missing-release-page --set-string releaseValue=broken; then
  echo "the failing release unexpectedly succeeded" >&2
  exit 1
fi
h history "$RELEASE" -o json | python3 -c 'import json, sys; history = json.load(sys.stdin); assert [r["status"] for r in history] == ["superseded", "superseded", "failed", "deployed"], history'
kn rollout status deployment/web --timeout=90s
[[ "$(kn get configmap release-config -o jsonpath='{.data.value}')" == healthy-update ]]
[[ "$(kn get deployment web -o jsonpath='{.spec.template.spec.containers[0].readinessProbe.httpGet.path}')" == / ]]
kn wait --for=jsonpath='{.status.phase}'=Healthy rolloutpolicy/web --timeout=90s
[[ -z "$(kn get events --field-selector reason=RolloutRollbackPending -o name)" ]]

echo "Switch recovery ownership to litek8s and roll back a bad image"
kn patch rolloutpolicy web --type merge -p '{"spec":{"mode":"AutomaticRollback"}}' >/dev/null
kn patch deployment web --type merge -p '{"spec":{"progressDeadlineSeconds":20}}' >/dev/null
kn set image deployment/web nginx=registry.invalid/missing-rollout-image:1 >/dev/null
kn wait --for=jsonpath='{.status.phase}'=RolledBack rolloutpolicy/web --timeout=150s
kn rollout status deployment/web --timeout=90s
[[ "$(kn get deployment web -o jsonpath='{.spec.template.spec.containers[0].image}')" == "$IMAGE" ]]
[[ "$(kn get configmap release-config -o jsonpath='{.data.value}')" == healthy-update ]]
[[ -n "$(kn get events --field-selector reason=RolloutRolledBack -o name)" ]]
echo "PASS: Helm restored the release and litek8s restored the Deployment template."
