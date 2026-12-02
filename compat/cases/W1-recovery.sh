# The hook restarts a process in a disposable cluster. It accepts "agent NODE"
# or "server" and returns after starting the replacement process.
case_def workflow_pvc_recovery W1 480 "local claim contents survive Pod replacement and agent and server restarts"
t_workflow_pvc_recovery() {
    [[ -x "${SPEC12_RESTART_HOOK:-}" ]] || { echo "set an executable SPEC12_RESTART_HOOK" >&2; return 1; }
    use_ns workload
    local worker volume checksum
    worker=$(k get nodes -l '!node-role.kubernetes.io/control-plane' -o jsonpath='{.items[0].metadata.name}')
    [[ -n "$worker" ]] || { echo "a worker node is required to restart its agent independently" >&2; return 1; }
    k -n "$NS" apply -f - <<EOF_MANIFEST
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: data}
spec:
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 16Mi}}
EOF_MANIFEST
    workflow_pvc_pod writer "$worker"
    k -n "$NS" wait --for=condition=Ready pod/writer --timeout=120s
    volume=$(k -n "$NS" get pvc data -o jsonpath='{.spec.volumeName}')
    [[ -n "$volume" ]]
    k -n "$NS" exec writer -- sh -ec 'dd if=/dev/urandom of=/data/sentinel bs=1024 count=32; sync'
    checksum=$(k -n "$NS" exec writer -- sha256sum /data/sentinel)
    [[ "$checksum" =~ ^[0-9a-f]{64}[[:space:]] ]]
    k -n "$NS" delete pod writer --timeout=60s
    workflow_pvc_pod reader ''
    k -n "$NS" wait --for=condition=Ready pod/reader --timeout=120s
    workflow_pvc_verify "$volume" "$worker" "$checksum"

    "$SPEC12_RESTART_HOOK" agent "$worker"
    wait_for 90 workflow_pvc_verify "$volume" "$worker" "$checksum"
    workflow_pvc_remount "$volume" "$worker" "$checksum"

    "$SPEC12_RESTART_HOOK" server
    wait_for 90 workflow_pvc_verify "$volume" "$worker" "$checksum"
    workflow_pvc_remount "$volume" "$worker" "$checksum"
    echo "PVC data mounted on $worker in $volume after each restart"
}

workflow_pvc_remount() {
    k -n "$NS" delete pod reader --timeout=60s
    workflow_pvc_pod reader ''
    k -n "$NS" wait --for=condition=Ready pod/reader --timeout=120s
    workflow_pvc_verify "$@"
}

workflow_pvc_pod() {
    local name=$1 worker=$2
    {
        cat <<EOF_MANIFEST
apiVersion: v1
kind: Pod
metadata: {name: $name}
spec:
  terminationGracePeriodSeconds: 1
  volumes: [{name: data, persistentVolumeClaim: {claimName: data}}]
  containers:
  - name: reader
    image: busybox:1.36.1
    command: [sleep, "3600"]
    volumeMounts: [{name: data, mountPath: /data}]
EOF_MANIFEST
        if [[ -n "$worker" ]]; then
            printf '  nodeSelector: {kubernetes.io/hostname: %s}\n' "$worker"
        fi
    } | k -n "$NS" apply -f -
}

workflow_pvc_verify() {
    local binding node checksum
    binding=$(k -n "$NS" get pvc data -o 'jsonpath={.status.phase}/{.spec.volumeName}') || return 1
    node=$(k -n "$NS" get pod reader -o jsonpath='{.spec.nodeName}') || return 1
    checksum=$(with_timeout 10 kubectl -n "$NS" exec reader -- sha256sum /data/sentinel) || return 1
    expect_eq "$binding" "Bound/$1" && expect_eq "$node" "$2" && expect_eq "$checksum" "$3"
}

case_def workflow_pod_recovery W1 240 "a Service reaches the replacement for its deleted Deployment Pod"
t_workflow_pod_recovery() {
    use_ns workload
    k -n "$NS" apply -f - <<'EOF_MANIFEST'
apiVersion: apps/v1
kind: Deployment
metadata: {name: recover}
spec:
  replicas: 1
  selector: {matchLabels: {app: recover}}
  template:
    metadata: {labels: {app: recover}}
    spec:
      terminationGracePeriodSeconds: 1
      containers:
      - name: web
        image: busybox:1.36.1
        command: [sh, -ec, 'mkdir -p /www; hostname >/www/index.html; exec httpd -f -p 8080 -h /www']
        readinessProbe: {httpGet: {port: 8080}, periodSeconds: 1}
---
apiVersion: v1
kind: Service
metadata: {name: recover}
spec:
  selector: {app: recover}
  ports: [{port: 80, targetPort: 8080}]
EOF_MANIFEST
    client_pod
    k -n "$NS" rollout status deployment/recover --timeout=60s
    local before
    before=$(workflow_recovery_pod)
    [[ -n "$before" ]]
    wait_for 30 workflow_recovery_response "$before"
    k -n "$NS" delete pod "$before" --timeout=30s
    wait_for 60 workflow_recovery_replacement "$before"
}

workflow_recovery_pod() {
    k --request-timeout=5s -n "$NS" get pods -l app=recover -o jsonpath='{.items[0].metadata.name}'
}

workflow_recovery_replacement() {
    local after
    after=$(workflow_recovery_pod) || return 1
    [[ -n "$after" && "$1" != "$after" ]] && workflow_recovery_response "$after"
}

workflow_recovery_response() {
    local actual
    actual=$(with_timeout 10 kubectl -n "$NS" exec client -- wget -qO- -T 3 http://recover/) || return 1
    expect_eq "$actual" "$1"
}
