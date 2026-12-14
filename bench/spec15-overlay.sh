#!/usr/bin/env bash
# Run on a disposable fixture driver. Usage:
# spec15-overlay.sh KUBECONFIG KUBE_SYSTEM_UID SSH_CONFIG NODE_A NODE_B NEW_RESULTS_DIR
# Supply a private SSH config with both Node names as aliases, pinned known_hosts,
# and IdentityFile. Each 1-vCPU / 2 GiB or larger node needs sudo -n python3, crun,
# WireGuard, --enable-microvm, and the administrator eligibility label below.
# SPEC15_NODE_DIR is the common --node-dir. No service manager layout is assumed.
set -euo pipefail
umask 077
fail() { echo "spec15 overlay: $*" >&2; exit 1; }
[[ $# == 6 ]] || fail "expected KUBECONFIG KUBE_SYSTEM_UID SSH_CONFIG NODE_A NODE_B NEW_RESULTS_DIR"
config=$1 cluster=$2 ssh_config=$3 a=$4 b=$5 out=$6
node_dir=${SPEC15_NODE_DIR:-/var/lib/spec12/node}
image=${SPEC15_IMAGE:-docker.io/library/busybox:1.36.1}
label=litek8s.dev.node-restriction.kubernetes.io/microvm
[[ -s $config && -s $ssh_config && -n $cluster && $a != "$b" ]] || fail 'supply explicit fixture credentials and two distinct nodes'
[[ $image =~ ^[a-zA-Z0-9_./:@+-]+$ && $node_dir =~ ^/[a-zA-Z0-9_./-]+$ ]] || fail 'invalid image or node directory'
for node in "$a" "$b"; do
    [[ $node =~ ^[a-z0-9][a-z0-9.-]*$ ]] || fail 'invalid Node name'
done
mkdir -- "$out"
namespace=spec15-overlay-$(openssl rand -hex 6)
k() { kubectl --kubeconfig "$config" --request-timeout=570s "$@"; }
p() { k -n "$namespace" "$@"; }
guard() { [[ $(k get ns kube-system -o jsonpath='{.metadata.uid}') == "$cluster" ]]; }
pass() { printf '%s\tPASS\n' "$1" | tee -a "$out/cases.tsv"; }

# Pass only simple words to the remote login shell. Never copy a credential,
# forward an agent or rely on the local driver's current cluster.
inspect() {
    local node=$1 arg
    shift
    for arg in "$@"; do [[ $arg =~ ^[a-zA-Z0-9_.-]+$ ]] || fail "invalid inspection argument"; done
    ssh -F "$ssh_config" -o BatchMode=yes -o StrictHostKeyChecking=yes -o IdentitiesOnly=yes \
        -o ForwardAgent=no -o ClearAllForwardings=yes -o ConnectTimeout=10 \
        "$node" sudo -n python3 -I - "$node_dir" "$@" <<'PY'
import json, os, subprocess, sys, time
from pathlib import Path

root, action, *args = sys.argv[1:]
root = Path(root)
def ip(*words):
    return json.loads(subprocess.check_output(["ip", "-j", *words]))

wg = Path("/sys/class/net/litek8s-wg")
if action == "host":
    address, = args
    assert any(addr["local"] == address for dev in ip("-4", "addr")
               for addr in dev["addr_info"]), "SSH target does not own the Node IP"
    assert wg.is_dir() and (root / "crun").is_dir(), "missing WireGuard or crun"
    print(Path("/proc/sys/kernel/random/boot_id").read_text().strip())
elif action == "traffic":
    for peer in args:
        assert ip("route", "get", peer)[0]["dev"] == wg.name, peer
    print(*(int((wg / "statistics" / field).read_text()) for field in ("rx_bytes", "tx_bytes")))
else:
    generation, address, *identity = args
    tap = Path("/sys/class/net/lkv" + generation[:12])
    group = Path("/sys/fs/cgroup/litek8s/microvms") / generation
    lease = root / "crun/ipam" / address
    journal = root / "microvm" / (generation + ".json")
    if action == "removed":
        paths = [tap, group, lease, journal, Path("/run/litek8s/microvm") / generation]
        for _ in range(120):
            if not any(path.exists() for path in paths):
                sys.exit(0)
            time.sleep(0.5)
        sys.exit("resources left behind: " + str([str(p) for p in paths if p.exists()]))
    uid, boot, attempt = identity
    vm = json.loads(journal.read_text())
    assert vm["phase"] == "Ready" and vm["id"] == generation and attempt in vm["attempts"]
    assert (vm["pod_uid"], vm["address"], vm["boot_id"]) == (uid, address, boot)
    assert lease.read_text().strip() == "microvm-" + generation
    assert (tap / "ifalias").read_text().strip() == "litek8s-microvm:" + generation
    pid, = (group / "cgroup.procs").read_text().split()
    proc = Path("/proc") / pid
    for fd in (proc / "fd").iterdir():
        try:
            if os.readlink(fd) in ("anon_inode:kvm-vm", "anon_inode:[kvm-vm]"):
                break
        except FileNotFoundError:
            continue
    else:
        sys.exit("no KVM VM descriptor")
    print(pid, (proc / "stat").read_text().split(") ")[1].split()[19], tap.name)
PY
}

guard || fail 'kube-system UID mismatch'
declare -A host ip generation guest lease
for node in "$a" "$b"; do
    address=$(k get node "$node" -o json | jq -er --arg label "$label" '
        select(.metadata.labels[$label] == "true" and .metadata.annotations["litek8s.dev/wireguard-public-key"] != null)
        | select(any(.status.conditions[]; .type == "Ready" and .status == "True"))
        | first(.status.addresses[] | select(.type == "InternalIP") | .address | select(contains(":") | not))')
    host[$node]=$(inspect "$node" host "$address")
    [[ ${host[$node]} =~ ^[0-9a-f-]{36}$ ]] || fail "invalid boot ID on $node"
    printf '%s\t%s\t%s\n' "$node" "$address" "${host[$node]}" >> "$out/nodes.tsv"
done
[[ ${host[$a]} != "${host[$b]}" ]] || fail 'SSH aliases resolve to the same kernel'
pass fixture

ns_uid='' class_uid=''
cleanup() {
    local status=$? node
    trap - EXIT
    guard || fail 'cluster identity changed during teardown'
    if [[ -n $ns_uid ]]; then
        [[ $(k get ns "$namespace" -o jsonpath='{.metadata.uid}') == "$ns_uid" ]] || fail 'namespace identity changed'
        p get events -o wide > "$out/events.txt" || status=1
        p get pods -o wide > "$out/pods.txt" || status=1
        k delete namespace "$namespace" --timeout=150s || status=1
    fi
    if [[ -n $class_uid ]]; then
        [[ $(k get runtimeclass "$namespace" -o jsonpath='{.metadata.uid}') == "$class_uid" ]] || fail 'RuntimeClass identity changed'
        k delete runtimeclass "$namespace" --timeout=30s || status=1
    fi
    for node in "$a" "$b"; do
        if [[ -n ${generation[$node]:-} ]]; then
            inspect "$node" removed "${generation[$node]}" "${lease[$node]}" || status=1
        fi
    done
    if (( status == 0 )); then pass teardown; fi
    exit "$status"
}
trap cleanup EXIT
ns_uid=$(k create namespace "$namespace" -o jsonpath='{.metadata.uid}')
class_uid=$(k create -o jsonpath='{.metadata.uid}' -f - <<YAML
apiVersion: node.k8s.io/v1
kind: RuntimeClass
metadata: {name: $namespace}
handler: microvm
overhead:
  podFixed: {cpu: 20m, memory: 8Mi}
scheduling:
  nodeSelector: {$label: "true"}
YAML
)
create_pod() {
    local name=$1 node=$2 runtime='' cpu=100m mem=16Mi
    if [[ $name == vm-* ]]; then
        runtime="runtimeClassName: $namespace"
        cpu=400m mem=32Mi
    fi
    p create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $name, labels: {app: $name}}
spec:
  $runtime
  nodeSelector: {kubernetes.io/hostname: "$node"}
  automountServiceAccountToken: false
  terminationGracePeriodSeconds: 1
  containers:
  - name: app
    image: "$image"
    imagePullPolicy: IfNotPresent
    command: [sh, -ec, "echo $name > /tmp/index.html; exec httpd -f -p 8080 -h /tmp"]
    resources: {requests: {cpu: 20m, memory: 4Mi}, limits: {cpu: $cpu, memory: $mem}}
    readinessProbe:
      httpGet: {path: /, port: 8080}
      periodSeconds: 2
YAML
}
for side in a b; do
    create_pod "crun-$side" "${!side}"
    create_pod "vm-$side" "${!side}"
done
p expose pod vm-b --name=backend --port=8080 --target-port=8080
for pod in crun-a crun-b vm-a vm-b; do
    p wait --for=condition=Ready "pod/$pod" --timeout=540s
done

identity() {
    local pod=$1 node=$2 object uid cid boot attempt
    object=$(p get pod "$pod" -o json)
    uid=$(jq -er --arg node "$node" 'select(.spec.nodeName == $node) | .metadata.uid' <<< "$object")
    ip[$pod]=$(jq -er '.status.podIP' <<< "$object")
    cid=$(jq -er '.status.containerStatuses[0] | select(.ready and .restartCount == 0) | .containerID' <<< "$object")
    boot=$(p exec "$pod" -- cat /proc/sys/kernel/random/boot_id)
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$pod" "$node" "$uid" "${ip[$pod]}" "$cid" "$boot"
    if [[ $pod == crun-* ]]; then
        [[ $cid == crun://* && $boot == "${host[$node]}" ]] || fail "$pod is not a host process"
    else
        [[ $cid =~ ^microvm://vm-([a-f0-9]{32})\.([a-f0-9]{32})$ ]] || fail "$pod lacks microVM ownership"
        generation[$node]=${BASH_REMATCH[1]}
        attempt=${BASH_REMATCH[2]}
        lease[$node]=${ip[$pod]}
        guest[$node]=$boot
        [[ $boot != "${host[$a]}" && $boot != "${host[$b]}" ]] || fail "$pod shares a node kernel"
        inspect "$node" kvm "${generation[$node]}" "${ip[$pod]}" "$uid" "$boot" "$attempt"
    fi
}
capture() {
    identity crun-a "$a"
    identity crun-b "$b"
    identity vm-a "$a"
    identity vm-b "$b"
    [[ ${guest[$a]} != "${guest[$b]}" ]] || fail 'VM kernels are not distinct'
}
capture > "$out/initial.tsv"
service=$(p get service backend -o jsonpath='{.spec.clusterIP}')
[[ $service =~ ^[0-9.]+$ && $service != "${ip[vm-b]}" ]] || fail 'invalid ClusterIP'
pass placement-and-kvm

sample() {
    inspect "$a" traffic "${ip[vm-b]}" "${ip[crun-b]}"
    inspect "$b" traffic "${ip[vm-a]}" "${ip[crun-a]}"
}
sample > "$out/before.tsv"
# Only a failed HTTP request *inside* a live container can establish denial.
probe() {
    local src=$1 dst=$2 expected=$3 reply deadline=$((SECONDS + 40))
    while :; do
        # shellcheck disable=SC2016 # Expand the URL and body inside the source Pod.
        reply=$(p exec "$src" -- sh -c '
            if body=$(wget -T 3 -qO- "http://$1:8080/"); then echo "$body"; else echo blocked; fi
        ' sh "$dst")
        if [[ $reply == "$expected" ]]; then
            printf '%s\t%s\t%s\n' "$src" "$dst" "$reply" >> "$out/traffic.tsv"
            return
        fi
        (( SECONDS < deadline )) || fail "$src -> $dst expected $expected, got $reply"
        sleep 1
    done
}
for side in a b; do
    peer=a
    if [[ $side == a ]]; then peer=b; fi
    probe "vm-$side" "${ip[vm-$peer]}" "vm-$peer"
    probe "vm-$side" "${ip[crun-$peer]}" "crun-$peer"
    probe "crun-$side" "${ip[vm-$peer]}" "vm-$peer"
done
sample > "$out/after.tsv"
paste "$out/before.tsv" "$out/after.tsv" | awk 'NF != 4 || $3 <= $1 || $4 <= $2 {exit 1} END {if (NR != 2) exit 1}' \
    || fail 'WireGuard byte counters did not increase in both directions'
pass cross-node-wireguard
for src in vm-a crun-a; do
    probe "$src" "$service" vm-b
    probe "$src" "backend.$namespace.svc.cluster.local" vm-b
done
pass clusterip-and-dns

p create -f - <<YAML
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: restrict-backend}
spec:
  podSelector: {matchLabels: {app: vm-b}}
  policyTypes: [Ingress]
  ingress:
  - from:
    - podSelector: {matchLabels: {app: crun-a}}
YAML
probe vm-a "${ip[vm-b]}" blocked
probe vm-a "$service" blocked
probe vm-a "${ip[crun-b]}" crun-b
probe crun-a "${ip[vm-b]}" vm-b
probe crun-a "$service" vm-b
p delete networkpolicy restrict-backend --timeout=30s
probe vm-a "${ip[vm-b]}" vm-b
probe vm-a "$service" vm-b
pass network-policy
capture > "$out/final.tsv"
cmp "$out/initial.tsv" "$out/final.tsv"
pass stable-identities
