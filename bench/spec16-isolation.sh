#!/usr/bin/env bash
# Run only in a disposable spec12 fixture. SPEC16_STANDARD=1 also supports upstream Kubernetes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?set BENCH_WORK to the bundled fixture}"
config="$BENCH_WORK/spec12.kubeconfig"
standard=${SPEC16_STANDARD:-0}
if [[ $standard == 1 ]]; then
    spec12_owns "$BENCH_WORK" bundled || spec12_owns "$BENCH_WORK" reference || spec12_owns "$BENCH_WORK" reference-v1.37.3
else
    spec12_owns "$BENCH_WORK" bundled
fi
spec12_check_uid "$BENCH_WORK" "$config"
k() { kubectl --kubeconfig "$config" "$@"; }
nodes=$(k get nodes -o json | jq -er --arg standard "$standard" '
    [.items[] | select($standard == "1" or .metadata.annotations["litek8s.dev/namespace-isolation-ready"] == "true")
     | .metadata.name] | sort | select(length > 0) | join(" ")')
read -ra hosts <<< "$nodes"
if [[ ${SPEC16_SAME_NODE:-0} == 1 ]]; then
    hosts=("${hosts[0]}")
elif (( ${#hosts[@]} < 2 )); then
    echo "Set SPEC16_SAME_NODE=1 for a local trial or provide two guarded nodes" >&2
    exit 1
fi
umask 077
work=$(mktemp -d)
a="scope-a-$$"
b="scope-b-$$"
created=()
cleanup() {
    rm -rf "$work"
    if (( ${#created[@]} )); then
        spec12_check_uid "$BENCH_WORK" "$config" && k delete namespace "${created[@]}" --timeout=120s
    fi
}
trap cleanup EXIT
user() { local identity=$1; shift; kubectl --kubeconfig "$work/$identity" "$@"; }
denied() {
    local error
    if error=$("$@" 2>&1); then echo "unexpected success: $*" >&2; exit 1; fi
    grep -qi 'forbidden' <<< "$error" || { echo "$error" >&2; exit 1; }
}
enroll() {
    if [[ $standard == 1 ]]; then
        k create namespace "$1"
        return
    fi
    k create -f - <<YAML
apiVersion: v1
kind: Namespace
metadata:
  name: $1
  labels: {litek8s.dev/isolation: isolated}
  annotations: {litek8s.dev/allowed-images: 'busybox:1.36.1'}
YAML
}
for ns in "$a" "$b"; do
    enroll "$ns"
    created+=("$ns")
    k -n "$ns" create serviceaccount client
    k -n "$ns" create secret generic sentinel --from-literal=value="$ns"
    k -n "$ns" annotate secret sentinel litek8s.dev/workload-input=true
    k -n "$ns" create role client --verb=get,list,watch --resource=secrets,pods,services
    k -n "$ns" create rolebinding client --role=client --serviceaccount="$ns:client"
    # Remove every operator credential, including the client certificate.
    k -n "$ns" create token client > "$work/token"
    k config view --minify --raw -o json | jq --rawfile token "$work/token" '
        .users = [{name:"client",user:{token:($token | rtrimstr("\n"))}}]
        | .contexts[0].context.user = "client"' > "$work/$ns"
    rm "$work/token"
    if [[ $standard != 1 ]]; then
        k -n "$ns" create quota budget --hard=pods=5,requests.cpu=2,requests.memory=512Mi,limits.cpu=5,limits.memory=3Gi
    fi
    node=${hosts[0]}
    if [[ $ns == "$b" ]]; then node=${hosts[${#hosts[@]}-1]}; fi
    k -n "$ns" create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: app, labels: {app: app}}
spec:
  nodeName: $node
  securityContext: {runAsUser: 1000}
  terminationGracePeriodSeconds: 1
  containers:
  - name: app
    image: busybox:1.36.1
    command: [sh, -ec, 'cp /input/value /tmp/index.html; exec httpd -f -p 8080 -h /tmp']
    readinessProbe: {tcpSocket: {port: 8080}, periodSeconds: 1}
    volumeMounts: [{name: input, mountPath: /input, readOnly: true}]
  volumes: [{name: input, secret: {secretName: sentinel}}]
---
apiVersion: v1
kind: Service
metadata: {name: app}
spec:
  selector: {app: app}
  ports: [{port: 8080, targetPort: 8080}]
YAML
done
for ns in "$a" "$b"; do
    peer=$a; if [[ $ns == "$a" ]]; then peer=$b; fi
    k -n "$ns" wait --for=condition=Ready pod/app --timeout=180s
    user "$ns" -n "$ns" get secret sentinel -o json | jq -e --arg ns "$ns" '(.data.value | @base64d) == $ns'
    user "$ns" -n "$ns" get pod app
    denied user "$ns" -n "$peer" get secret sentinel
    denied user "$ns" -n "$peer" get pods
    denied user "$ns" -n "$peer" logs app
    denied user "$ns" get secrets -A
    denied user "$ns" -n "$ns" create token client
    denied user "$ns" label namespace "$ns" litek8s.dev/isolation=trusted --overwrite
    [[ $(k -n "$ns" exec app -- wget -qO- http://127.0.0.1:8080) == "$ns" ]]
done
leader() {
    k --request-timeout=4s get --raw /apis/server.litek8s.dev/v1/servers | jq -er '
        select(([.servers[] | select(.voter) | .name] | sort) == ["lk1","lk2","lk3"])
        | [.servers[] | select(.voter and .leader) | .name] | select(length == 1) | .[0]'
}
if [[ ${SPEC16_RESTORE:-0} == 1 ]]; then
    [[ $standard == 0 && ${SPEC12_BUNDLED_HA:-0} == 0 ]]
    spec12_owns "$BENCH_WORK" bundled
    spec12_check_uid "$BENCH_WORK" "$config"
    [[ -s "$BENCH_WORK/vms/lk1/qemu.pid" && ! -e "$BENCH_WORK/vms/lk1/target" ]]
    "$here/vm.sh" ssh lk1 'sudo bash -se' <<'SH'
set -euo pipefail
cd /var/lib/spec12
# Only the disposable single-server fixture has a standalone WAL.
if systemctl cat spec12-kube | grep -Eq -- '--cluster-init|--server=|--storage-backend='; then exit 1; fi
snapshot=$(mktemp -d /var/lib/spec12/recovery.XXXXXX)
systemctl stop spec12-kube
trap 'systemctl start spec12-kube' EXIT
cp -a api "$snapshot/offline"
# Test a replacement provider against a separate copy in a private network.
cp -a "$snapshot/offline" "$snapshot/probe"
if LITEK8S_HOME="$snapshot/home" timeout 15 unshare -n ./kube apiserver --no-node \
    --data-dir="$snapshot/probe" --kubeconfig="$snapshot/config" --policy-provider=none \
    --no-cluster-dns --in-cluster-port=0 --listen=127.0.0.1:6443 >"$snapshot/probe.log" 2>&1; then
    echo 'Restored protected data without a policy provider' >&2
    exit 1
fi
grep -F 'namespace isolation: requires enforcing RBAC' "$snapshot/probe.log"
mv api "$snapshot/original"
mv "$snapshot/offline" api || { mv "$snapshot/original" api; exit 1; }
systemctl start spec12-kube
trap - EXIT
rm -rf "$snapshot"
SH
    for _ in {1..60}; do
        if spec12_check_uid "$BENCH_WORK" "$config" 2>/dev/null; then break; fi
        sleep 1
    done
    spec12_check_uid "$BENCH_WORK" "$config"
    user "$a" -n "$a" get secret sentinel -o json | jq -e --arg ns "$a" '(.data.value | @base64d) == $ns'
    denied user "$a" -n "$b" get secret sentinel
    echo "Restored standalone state and rejected a missing policy provider"
fi
if [[ ${SPEC12_BUNDLED_HA:-0} == 1 ]]; then
    spec12_owns "$BENCH_WORK" bundled
    old=$(leader)
    [[ $old =~ ^lk[123]$ && -s "$BENCH_WORK/vms/$old/qemu.pid" && ! -e "$BENCH_WORK/vms/$old/target" ]]
    spec12_check_uid "$BENCH_WORK" "$config"
    "$here/vm.sh" ssh "$old" 'sudo systemctl stop spec12-kube && sleep 8 && sudo systemctl start spec12-kube'
    for _ in {1..60}; do
        if new=$(leader 2>/dev/null) && [[ $new != "$old" ]]; then break; fi
        sleep 1
    done
    [[ -n $new && $new != "$old" ]]
    spec12_check_uid "$BENCH_WORK" "$config"
    k wait --for=condition=Ready node/lk1 node/lk2 node/lk3 --timeout=90s
    user "$a" -n "$a" get secret sentinel -o json | jq -e --arg ns "$a" '(.data.value | @base64d) == $ns'
    denied user "$a" -n "$b" get secret sentinel
    echo "Scoped credentials survived leader change from $old to $new"
fi
ip=$(k -n "$b" get pod app -o jsonpath='{.status.podIP}')
service=$(k -n "$b" get service app -o jsonpath='{.spec.clusterIP}')
[[ -n $ip && -n $service && $service != None ]]
probe() {
    # shellcheck disable=SC2016 # expanded by the container shell
    k -n "$a" exec app -- sh -ec 'if data=$(wget -T 2 -qO- "http://$1:8080"); then echo "$data"; else echo denied; fi' sh "$1"
}
expect() {
    local value target
    for target in "$ip" "$service"; do
        for _ in {1..10}; do
            value=$(probe "$target")
            if [[ $value == "$1" ]]; then break; fi
            sleep 1
        done
        if [[ $value != "$1" ]]; then
            echo "expected $1 from $target, got $value" >&2
            exit 1
        fi
    done
}
grant() {
    local target=$1 other=$2 direction=$3 field=$4 uid=""
    if [[ $standard != 1 ]]; then
        uid=", litek8s.dev/namespace-uid: $(k get namespace "$other" -o jsonpath='{.metadata.uid}')"
    fi
    k -n "$target" create -f - <<YAML
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: grant}
spec:
  podSelector: {matchLabels: {app: app}}
  policyTypes: [${direction}]
  $(tr '[:upper:]' '[:lower:]' <<< "$direction"):
  - $field:
    - namespaceSelector:
        matchLabels: {kubernetes.io/metadata.name: "$other"$uid}
      podSelector: {matchLabels: {app: app}}
    ports: [{port: 8080, protocol: TCP}]
YAML
}
k -n "$b" create rolebinding shared --role=client --serviceaccount="$a:client"
if [[ $standard == 1 ]]; then
    user "$a" -n "$b" get secret sentinel -o json | jq -e --arg ns "$b" '(.data.value | @base64d) == $ns'
    expect "$b"
    for ns in "$a" "$b"; do
        k -n "$ns" create -f - <<YAML
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: baseline}
spec:
  podSelector: {}
  policyTypes: [Ingress, Egress]
YAML
    done
else
    denied user "$a" -n "$b" get secret sentinel
fi
k -n "$b" delete rolebinding shared
denied user "$a" -n "$b" get secret sentinel
expect denied
grant "$a" "$b" Egress to
expect denied
grant "$b" "$a" Ingress from
expect "$b"
k -n "$b" delete networkpolicy grant
expect denied
[[ $(k -n "$b" exec app -- wget -qO- http://127.0.0.1:8080) == "$b" ]]
k -n "$a" delete rolebinding client
denied user "$a" -n "$a" get secret sentinel
k delete namespace "$b" --timeout=120s
enroll "$b"
k -n "$b" create serviceaccount client
k -n "$b" create secret generic sentinel --from-literal=value=new
if error=$(user "$b" -n "$b" get secret sentinel 2>&1); then exit 1; fi
grep -Eiq 'unauthorized|must be logged in|provide credentials' <<< "$error"
echo "Paired identities, network approval and revocation, and namespace reuse passed on ${hosts[*]}"
