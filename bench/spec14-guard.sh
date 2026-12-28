#!/usr/bin/env bash
# Run against three fresh bundled nodes from bench/spec12-cluster.sh.
# The receiving node relays a NodePort to an untrusted Pod on another node.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?set BENCH_WORK to the bundled fixture}"
config="$BENCH_WORK/spec12.kubeconfig"
spec12_owns "$BENCH_WORK" bundled
spec12_check_uid "$BENCH_WORK" "$config"
for node in lk1 lk2 lk3; do
    [[ -f "$BENCH_WORK/vms/$node/qemu.pid" && ! -e "$BENCH_WORK/vms/$node/target" ]]
done
ns=spec14-guard
k() { kubectl --kubeconfig "$config" -n "$ns" "$@"; }
k get nodes -o json | jq -e '
    [.items[] | select(.metadata.annotations["litek8s.dev/workload-guard-ready"]=="true") |
    .metadata.name] | sort == ["lk1","lk2","lk3"]'
k create namespace "$ns"
trap 'kubectl --kubeconfig "$config" delete namespace "$ns" --timeout=90s' EXIT
# These Pods rely on Restricted exemptions. The Linux worker cannot
# implement either sandbox and must stop before launching a container.
k label namespace "$ns" pod-security.kubernetes.io/enforce=restricted
k create -f - <<'PODS'
apiVersion: v1
kind: Pod
metadata: {name: windows}
spec:
  nodeName: lk2
  os: {name: windows}
  securityContext: {runAsNonRoot: true}
  containers:
  - {name: app, image: 'busybox:1.36.1', command: [sleep, '300']}
---
apiVersion: v1
kind: Pod
metadata: {name: userns}
spec:
  nodeName: lk2
  hostUsers: false
  securityContext:
    runAsUser: 0
    seccompProfile: {type: RuntimeDefault}
  containers:
  - name: app
    image: busybox:1.36.1
    command: [sleep, '300']
    securityContext: {allowPrivilegeEscalation: false, capabilities: {drop: [ALL]}}
PODS
for pod in windows userns; do
    k wait --for='jsonpath={.status.containerStatuses[0].state.waiting.reason}=CreateContainerConfigError' "pod/$pod" --timeout=45s
    k get pod "$pod" -o json | jq -e '
        .status.containerStatuses[0] | (.containerID // "") == "" and
        (.state.waiting.message | test("cannot run Windows Pods|does not support Pod user namespaces"))'
done
k delete pod windows userns --timeout=60s
k label namespace "$ns" litek8s.dev/isolation=untrusted
k create -f - <<'POD'
apiVersion: v1
kind: Pod
metadata:
  name: web
  labels: {app: guarded}
spec:
  nodeName: lk3
  securityContext: {runAsUser: 1000}
  terminationGracePeriodSeconds: 1
  initContainers:
  - name: setup
    image: busybox:1.36.1
    command: [sh, -ec, 'test "$(id -u)" = 1000']
  containers:
  - name: web
    image: busybox:1.36.1
    command: [sh, -ec, 'echo guarded-nodeport >/tmp/index.html; exec httpd -f -p 8080 -h /tmp']
    readinessProbe: {tcpSocket: {port: 8080}, periodSeconds: 1}
---
apiVersion: v1
kind: Service
metadata: {name: web}
spec:
  type: NodePort
  selector: {app: guarded}
  ports: [{port: 8080, targetPort: 8080}]
POD
k wait --for=condition=Ready pod/web --timeout=180s
port=$(k get service web -o jsonpath='{.spec.ports[0].nodePort}')
[[ $port =~ ^[0-9]+$ ]]
probe() {
    "$here/vm.sh" ssh lk2 "curl --max-time 14 -fsS http://192.168.77.$1:$port/"
}
allow() {
    local value
    for _ in {1..10}; do
        if value=$(probe "$1") && [[ $value == guarded-nodeport ]]; then return 0; fi
        sleep 1
    done
    echo "NodePort on 192.168.77.$1 failed to reach web" >&2
    return 1
}
deny() {
    # Test a live listener. A failed SSH session, missing listener or bad HTTP
    # response is not evidence that NetworkPolicy blocked the connection.
    local rc
    if probe 81; then
        echo "remote ingress unexpectedly allowed" >&2
        return 1
    else
        rc=$?
    fi
    [[ $rc == 52 || $rc == 56 || $rc == 28 ]] || return 1
    allow 83
}
allow 83
deny
k create -f - <<'POLICY'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: allow-web}
spec:
  podSelector: {matchLabels: {app: guarded}}
  policyTypes: [Ingress]
  ingress:
  - ports: [{protocol: TCP, port: 8080}]
POLICY
allow 81
k delete networkpolicy allow-web
sleep 2
deny
echo 'NodePort on the endpoint node stayed reachable. Remote ingress followed deny, allow, deny.'
k exec web -c web -- nslookup kubernetes.default.svc.cluster.local | grep -F 10.43.0.1
k patch pod web --subresource=ephemeralcontainers --type=merge \
    -p '{"spec":{"ephemeralContainers":[{"name":"inspect","image":"busybox:1.36.1","command":["sleep","600"]}]}}'
k wait --for='jsonpath={.status.ephemeralContainerStatuses[0].state.running.startedAt}' pod/web --timeout=90s
k get pod web -o json | jq -e '
    .status.initContainerStatuses[0].state.terminated.exitCode==0 and
    ([.spec.initContainers[],.spec.containers[],.spec.ephemeralContainers[]] |
    length==3 and all(.[]; .securityContext.allowPrivilegeEscalation==false and
    .securityContext.capabilities.drop==["ALL"]))'
# Evaluate the user ID in the ephemeral container.
# shellcheck disable=SC2016
k exec web -c inspect -- sh -ec '
    test "$(id -u)" = 1000
    grep -Eq "^CapEff:[[:space:]]+0+$" /proc/self/status
    grep -Eq "^NoNewPrivs:[[:space:]]+1$" /proc/self/status
    grep -Eq "^Seccomp:[[:space:]]+2$" /proc/self/status'
echo 'Guarded DNS, init, app and ephemeral containers passed.'
