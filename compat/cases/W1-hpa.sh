case_def workflow_hpa_cpu W1 540 "resource metrics scale a Deployment up and down on CPU load"
t_workflow_hpa_cpu() {
    workflow_hpa cpu
}

case_def workflow_hpa_memory W1 540 "resource metrics scale a Deployment up and down on memory load"
t_workflow_hpa_memory() {
    workflow_hpa memory
}

workflow_hpa() {
    local resource=$1 load_command pod pods
    local version
    version=$(k get --raw /version)
    if [[ "$version" == *+litek8s* ]]; then
        k get --raw /litek8s/v1/integrations | grep -Eq '"hpaController":[[:space:]]*"builtin"' || {
            echo "built-in HPA controller is disabled in this profile" >&2
            return 1
        }
    fi
    use_ns workload
    if [[ "$resource" == cpu ]]; then
        load_command='touch /work/load; while [ -f /work/load ]; do :; done; exec sleep 3600'
    else
        load_command='dd if=/dev/zero of=/work/load bs=1M count=20; exec sleep 3600'
    fi

    k -n "$NS" apply -f - <<EOF_MANIFEST
apiVersion: apps/v1
kind: Deployment
metadata: {name: scale}
spec:
  replicas: 1
  selector: {matchLabels: {app: scale}}
  template:
    metadata: {labels: {app: scale}}
    spec:
      terminationGracePeriodSeconds: 1
      containers:
      - name: load
        image: busybox:1.36.1
        command: [sh, -ec, '$load_command']
        resources:
          requests: {cpu: 100m, memory: 16Mi}
          limits: {cpu: 250m, memory: 48Mi}
        volumeMounts: [{name: work, mountPath: /work}]
      volumes:
      - name: work
        emptyDir: {medium: Memory, sizeLimit: 24Mi}
---
apiVersion: autoscaling/v2
kind: HorizontalPodAutoscaler
metadata: {name: scale}
spec:
  scaleTargetRef: {apiVersion: apps/v1, kind: Deployment, name: scale}
  minReplicas: 1
  maxReplicas: 2
  metrics:
  - type: Resource
    resource:
      name: $resource
      target: {type: Utilization, averageUtilization: 50}
  behavior:
    scaleDown: {stabilizationWindowSeconds: 20}
EOF_MANIFEST
    if ! wait_for 240 workflow_hpa_replicas 2; then
        k -n "$NS" describe hpa scale >&2
        k -n "$NS" get pods -o wide >&2
        return 1
    fi
    k -n "$NS" rollout status deployment/scale --timeout=60s
    k -n "$NS" get hpa scale -o wide
    pods=$(k -n "$NS" get pods -l app=scale -o name)
    while IFS= read -r pod; do
        k -n "$NS" exec "$pod" -- rm /work/load
    done <<<"$pods"
    if ! wait_for 150 workflow_hpa_replicas 1; then
        k -n "$NS" describe hpa scale >&2
        return 1
    fi
    k -n "$NS" rollout status deployment/scale --timeout=45s
    k -n "$NS" get hpa scale -o wide
}

workflow_hpa_replicas() {
    [[ "$(with_timeout 10 kubectl -n "$NS" get deployment scale -o jsonpath='{.spec.replicas}')" == "$1" ]]
}
