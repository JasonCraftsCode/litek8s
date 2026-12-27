#!/usr/bin/env bash
# Run on a two-node etcd + CRI + CNI cluster with CSI, HPA and rollout
# policy enabled. csi-integration-e2e.sh installs the reference driver.
set -euo pipefail
KCFG=${1:?usage: integrations-combined-e2e.sh /path/to/kubeconfig [storage-class]}
CLASS=${2:-spec11-csi}
NS=spec11-combined-$(date +%s)
k() { kubectl --kubeconfig "$KCFG" "$@"; }
kn() { k -n "$NS" "$@"; }
k get --raw /litek8s/v1/integrations | jq -e '
 .storageBackend == "etcd" and .storageReady and .podNetwork == "runtime"
 and .enableCsi and .enableRolloutPolicy and .hpaController == "builtin"'
k get nodes -o json | jq -e '[.items[] | select(.status.nodeInfo.containerRuntimeVersion | startswith("containerd://"))] | length >= 2'
k create namespace "$NS"
cleanup() {
    local rc=$?
    if [[ "$rc" != 0 ]]; then kn get pods,pvc,hpa,rolloutpolicy,deploy -o wide >&2 || true; fi
    kn delete deployment exercise --cascade=foreground --timeout=60s --ignore-not-found >/dev/null || true
    k delete namespace "$NS" --wait=false >/dev/null || true
}
trap cleanup EXIT

kn apply -f - <<YAML
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: shared}
spec:
  storageClassName: $CLASS
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 64Mi}}
---
apiVersion: rollouts.litek8s.dev/v1alpha1
kind: RolloutPolicy
metadata: {name: exercise}
spec: {deploymentName: exercise}
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: exercise
  annotations: {rollouts.litek8s.dev/policy: exercise}
spec:
  replicas: 1
  selector: {matchLabels: {app: exercise}}
  template:
    metadata: {labels: {app: exercise}}
    spec:
      terminationGracePeriodSeconds: 2
      containers:
      - name: app
        image: busybox:1.36.1
        command: ["sh", "-ec"]
        args:
        - |
          echo "\$HOSTNAME" >> /data/seen
          touch /work/load
          (while test -f /work/load; do :; done) &
          exec httpd -f -p 8080 -h /data
        readinessProbe: {httpGet: {path: /seen, port: 8080}, periodSeconds: 1}
        resources:
          requests: {cpu: 100m, memory: 8Mi}
          limits: {cpu: 250m, memory: 16Mi}
        volumeMounts:
        - {name: shared, mountPath: /data}
        - {name: work, mountPath: /work}
      volumes:
      - name: shared
        persistentVolumeClaim: {claimName: shared}
      - name: work
        emptyDir: {}
---
apiVersion: v1
kind: Service
metadata: {name: exercise}
spec:
  selector: {app: exercise}
  ports: [{port: 8080}]
---
apiVersion: autoscaling/v2
kind: HorizontalPodAutoscaler
metadata: {name: exercise}
spec:
  scaleTargetRef: {apiVersion: apps/v1, kind: Deployment, name: exercise}
  minReplicas: 1
  maxReplicas: 2
  metrics:
  - type: Resource
    resource:
      name: cpu
      target: {type: Utilization, averageUtilization: 50}
  behavior:
    scaleDown: {stabilizationWindowSeconds: 30}
YAML

kn wait pvc/shared --for='jsonpath={.status.phase}=Bound' --timeout=4m
kn wait deploy/exercise --for='jsonpath={.status.readyReplicas}=2' --timeout=4m
kn wait rolloutpolicy/exercise --for='jsonpath={.status.phase}=Healthy' --timeout=90s
first=$(kn get pods -l app=exercise -o jsonpath='{.items[0].metadata.name}')
origin=$(kn get pod "$first" -o jsonpath='{.spec.nodeName}')
peer=$(k get nodes -o json | jq -r --arg origin "$origin" '
 [.items[] | select(.metadata.name != $origin)
  | select(any(.status.conditions[]; .type == "Ready" and .status == "True"))
  | .metadata.name][0] // empty')
test -n "$peer"

image=busybox:1.37.0
kn set image deploy/exercise app="$image"
kn rollout status deploy/exercise --timeout=3m
kn wait rolloutpolicy/exercise --for='jsonpath={.status.lastHealthy.revision}=2' --timeout=90s
kn run peer --image=busybox:1.36.1 --restart=Never \
    --overrides="{\"spec\":{\"nodeName\":\"$peer\"}}" --command -- sleep 3600
kn wait pod/peer --for=condition=Ready --timeout=90s
kn exec peer -- wget -qO- http://exercise:8080/seen | grep -Fx "$first"
# Terminating Pods can still be Running. Use the names from the same snapshot
# that confirms both replacements are ready and the old Pods are gone.
deadline=$((SECONDS + 90))
until pods=$(kn get pods -l app=exercise -o json | jq -er --arg image "$image" '
    .items | select(length == 2 and all(.[];
        .metadata.deletionTimestamp == null and .status.phase == "Running" and
        any(.spec.containers[]; .name == "app" and .image == $image) and
        any(.status.conditions[]?; .type == "Ready" and .status == "True")))
    | .[].metadata.name'); do
    if ((SECONDS >= deadline)); then
        echo "Timed out waiting for two ready $image Pods after rollout" >&2
        exit 1
    fi
    sleep 1
done
while read -r pod; do
    kn exec "$pod" -- rm -f /work/load
done <<< "$pods"
kn wait deploy/exercise --for='jsonpath={.spec.replicas}=1' --timeout=3m
echo "The deployment scaled 1→2→1 and a peer node read its CSI data after the monitored rollout."
