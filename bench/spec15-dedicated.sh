#!/usr/bin/env bash
# Dedicated microVM functional qualification on a fresh Linux amd64 KVM node.
# Provision the KVM fixture with one vCPU, at least 2 GiB and separate 8 GiB
# OS and data disks. Use SPEC15_FUNCTIONAL_ONLY=1 for a different node shape.
# Set SPEC15_INTERRUPT_BOOT=1 to freeze and delete a partially booted VM.
# Set SPEC15_CAPACITY_ONLY=1 to test scheduling under a controlled reservation.
# The two-VM functional lane requires room for two 320 MiB reservations.
# Set SPEC15_SHARED_ONLY=1 to qualify shared microVMs on their own node.
# Keep the other spec15-*.sh scripts and spec15-registry.py beside this script.
# The new results directory must be on a root-protected path on the data disk.
# State, application logs and private enrollment logs remain in that directory.
set +x
set -euo pipefail
umask 077

fail() { printf 'spec15: %s\n' "$*" >&2; exit 1; }
[[ $# == 4 ]] || fail 'usage: bench/spec15-dedicated.sh LINUX_LITEK8S GUEST_ASSETS VMM_HELPER NEW_RESULTS_DIRECTORY'
[[ $(uname -s) == Linux && $(uname -m) == x86_64 && $EUID == 0 ]] || fail 'use root on a disposable Linux amd64 KVM node'
for tool in kubectl jq python3 crun ip iptables-save iptables-restore curl findmnt lsblk flock sha256sum; do
    command -v "$tool" >/dev/null || fail "missing fixture prerequisite $tool"
done
[[ -f $1 && -x $1 && -d $2 && -f $3 && -x $3 ]] || fail 'expected a Linux executable, guest asset directory and executable VMM helper'
[[ ${SPEC15_FUNCTIONAL_ONLY:-0} =~ ^[01]$ ]] || fail 'SPEC15_FUNCTIONAL_ONLY must be 0 or 1'
interrupt_boot=${SPEC15_INTERRUPT_BOOT:-0}
[[ $interrupt_boot =~ ^[01]$ ]] || fail 'SPEC15_INTERRUPT_BOOT must be 0 or 1'
shared_only=${SPEC15_SHARED_ONLY:-0}
[[ $shared_only =~ ^[01]$ ]] || fail 'SPEC15_SHARED_ONLY must be 0 or 1'
capacity_only=${SPEC15_CAPACITY_ONLY:-0}
[[ $capacity_only =~ ^[01]$ ]] || fail 'SPEC15_CAPACITY_ONLY must be 0 or 1'
if (( capacity_only )); then
    (( ! shared_only && ! ${SPEC15_FUNCTIONAL_ONLY:-0} )) || fail 'capacity requires its own microvm-host fixture'
fi
if (( shared_only )); then
    (( ! interrupt_boot )) || fail 'interrupted dedicated boot and shared qualification use separate runs'
    command -v bridge >/dev/null || fail 'missing fixture prerequisite bridge'
fi

exec 9>/run/litek8s-spec15-fixture.lock
flock -n 9 || fail 'a Spec 15 fixture already owns this host'
[[ ! -e /sys/class/net/litek8s0 ]] || fail 'this host already has a litek8s Pod bridge; provision a clean disposable node'
if [[ -r /sys/fs/cgroup/litek8s/cgroup.events ]] && grep -Fxq 'populated 1' /sys/fs/cgroup/litek8s/cgroup.events; then
    fail 'this host already has active litek8s cgroups; provision a clean disposable node'
fi
rules=$(iptables-save)
if grep -Eq '^:LITEK8S-' <<< "$rules"; then fail 'this host already has litek8s firewall rules'; fi

mkdir -- "$4" || fail 'the results directory must be new'
work=$(realpath -- "$4")
python3 - "$work" <<'PY'
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
for part in (path, *path.parents):
    info = part.stat()
    if info.st_uid != 0 or info.st_mode & 0o022:
        raise SystemExit(f"results must use root-owned directories protected from group and other writes: {part}")
PY
exec > >(tee -a "$work/run.log") 2>&1
printf 'Spec 15 results at %s\n' "$work"

lk=$work/installation/bin/litek8s
helper=$work/installation/bin/litek8s-microvm-vmm
assets=$work/installation/share/litek8s/microvm
node_dir=$work/node
api_dir=$work/api
export LITEK8S_HOME=$work/home KUBECONFIG=$work/kubeconfig
unset DOCKER_HOST DOCKER_CONTEXT LITEK8S_TOKEN LITEK8S_CRUN
node=spec15-node
namespace=spec15-dedicated
if (( shared_only )); then namespace=spec15-shared; fi
label=litek8s.dev.node-restriction.kubernetes.io/microvm
api_port=${SPEC15_API_PORT:-16443}
forward_port=${SPEC15_FORWARD_PORT:-21815}
image=${SPEC15_IMAGE:-docker.io/library/busybox:1.36.1}
[[ $image =~ ^[a-zA-Z0-9_./:@+-]+$ ]] || fail 'invalid SPEC15_IMAGE reference'
node_ip=${SPEC15_NODE_IP:-$(ip -j -4 route get 1.1.1.1 | jq -er '.[0].prefsrc')}
python3 - "$node_ip" "$api_port" "$forward_port" <<'PY'
import ipaddress
import sys

address = ipaddress.IPv4Address(sys.argv[1])
if address.is_loopback or address.is_unspecified:
    raise SystemExit("fixture needs a routable local IPv4 address")
ports = [int(port) for port in sys.argv[2:]]
if len(set(ports)) != len(ports) or not all(1024 <= port <= 65535 for port in ports):
    raise SystemExit("fixture needs distinct unprivileged API and port-forward port numbers")
PY
ip -j -4 addr show | jq -e --arg ip "$node_ip" 'any(.[].addr_info[]; .local == $ip)' >/dev/null
endpoint=https://$node_ip:$api_port
proxy_pid='' api_pid='' agent_pid='' forward_pid='' context='' frozen_cgroup=''
traffic_pid='' warm_pid='' denied_namespace=''
namespace_created=0

k() { kubectl --kubeconfig "$KUBECONFIG" --context "$context" --request-timeout=8s "$@"; }
p() { k --namespace "$namespace" "$@"; }
check() { printf '%s\n' "$1" | tee -a "$work/checks.txt"; }

stop_job() {
    local pid=$1 _
    [[ -n $pid ]] || return 0
    if jobs -pr | grep -Fxq "$pid"; then
        kill "$pid"
        for _ in {1..50}; do
            if ! jobs -pr | grep -Fxq "$pid"; then break; fi
            sleep 0.1
        done
        if jobs -pr | grep -Fxq "$pid"; then kill -KILL "$pid"; fi
    fi
    wait "$pid" 2>/dev/null || true
}

snapshot_vm() {
    local id=$1 target=$2 file
    mkdir -p "$target"
    file=/run/litek8s/microvm/$id/vmm.log
    if [[ -f $file ]]; then cp "$file" "$target/vmm.log" || true; fi
    for file in /sys/fs/cgroup/litek8s/microvms/"$id"/{cgroup.events,cgroup.procs,cpu.stat,memory.current,memory.events,memory.stat}; do
        if [[ -f $file ]]; then cp "$file" "$target/" || true; fi
    done
}

snapshot() {
    local label_name=$1 target="$work/evidence/$1" record id
    mkdir -p "$target"
    cp /proc/meminfo /proc/loadavg /proc/stat "$target/"
    if [[ -n $api_pid && -r /proc/$api_pid/smaps_rollup ]]; then
        cp "/proc/$api_pid/smaps_rollup" "$target/apiserver-smaps-rollup.txt" || true
        cp "/proc/$api_pid/stat" "$target/apiserver-stat.txt" || true
    fi
    if [[ -n $agent_pid && -r /proc/$agent_pid/smaps_rollup ]]; then
        cp "/proc/$agent_pid/smaps_rollup" "$target/agent-smaps-rollup.txt" || true
        cp "/proc/$agent_pid/stat" "$target/agent-stat.txt" || true
    fi
    ip -j -d link show > "$target/links.json"
    if [[ -n $context ]]; then
        k get nodes,pods,services,endpoints -A -o yaml > "$target/objects.yaml" 2> "$target/api-read-errors.txt" || true
        k get events -A -o yaml > "$target/events.yaml" 2>> "$target/api-read-errors.txt" || true
    fi
    shopt -s nullglob
    for record in "$node_dir"/microvm/*.json; do
        id=${record##*/}; id=${id%.json}
        [[ $id =~ ^[0-9a-f]{32}$ ]] || continue
        snapshot_vm "$id" "$target/$id"
        cp "$record" "$target/$id/record.json" || true
    done
    for record in "$node_dir"/microvm/groups/*.json; do
        id=$(jq -er '.generation | select(test("^[0-9a-f]{32}$"))' "$record") || continue
        snapshot_vm "$id" "$target/$id"
        cp "$record" "$target/$id/group.json" || true
    done
    shopt -u nullglob
    printf '%s\n' "$label_name" > "$target/checkpoint"
}

# shellcheck disable=SC2329 # invoked by the EXIT trap
cleanup() {
    local rc=$?
    trap - EXIT INT TERM
    set +e
    stop_job "$proxy_pid"
    snapshot exit
    stop_job "$forward_pid"
    stop_job "$traffic_pid"
    stop_job "$warm_pid"
    if [[ -n $frozen_cgroup && -w $frozen_cgroup/cgroup.freeze ]]; then printf '0\n' > "$frozen_cgroup/cgroup.freeze"; fi
    if (( namespace_created != 0 )) && [[ -n $context ]]; then
        if ! k delete namespace "$namespace" --wait=true --timeout=30s > "$work/cleanup.log" 2>&1; then
            printf 'Fixture namespace cleanup needs the disposable node to be discarded. See %s/cleanup.log\n' "$work" >&2
            (( rc != 0 )) || rc=1
        fi
    fi
    if [[ -n $denied_namespace && -n $context ]]; then
        k delete namespace "$denied_namespace" --ignore-not-found --wait=true --timeout=30s >> "$work/cleanup.log" 2>&1 || rc=1
    fi
    stop_job "$agent_pid"
    stop_job "$api_pid"
    printf '%s\n' "$rc" > "$work/exit-code"
    if (( rc != 0 )); then printf 'Spec 15 fixture failed. Evidence at %s\n' "$work" >&2; fi
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "${lk%/*}" "$assets" "$node_dir" "$api_dir" "$LITEK8S_HOME"
install -m 0755 -- "$1" "$lk"
install -m 0755 -- "$3" "$helper"
for name in manifest.json vmlinux initrd.gz root.img PACKAGES.txt; do
    [[ -f $2/$name && -s $2/$name ]] || fail "missing guest asset $name"
    install -m 0644 -- "$2/$name" "$assets/$name"
done
sha256sum "$lk" "$helper" "$assets"/* > "$work/artifact-sha256.txt"
cmp -s -- "$1" "$lk" || fail 'staged litek8s executable differs from the supplied artifact'
cmp -s -- "$3" "$helper" || fail 'staged VMM executable differs from the supplied artifact'
[[ $(sha256sum "$lk" | cut -d ' ' -f 1) == "$(jq -er .litek8sSha256 "$assets/manifest.json")" ]] \
    || fail 'guest image was built from a different litek8s executable'
"$lk" --version > "$work/litek8s-version.txt"
"$helper" --version > "$work/vmm-version.txt"
crun --version > "$work/crun-version.txt"
kubectl version --client -o json > "$work/kubectl-version.json"
uname -a > "$work/kernel.txt"
lsblk -b -J -o NAME,TYPE,SIZE,FSTYPE,MOUNTPOINTS > "$work/disks.json"
findmnt --json -T "$work" > "$work/data-filesystem.json"
cat /proc/meminfo > "$work/initial-meminfo.txt"
cat /proc/swaps > "$work/swaps.txt"
printf '%s\n' "$(nproc)" > "$work/vcpus.txt"
if [[ ${SPEC15_FUNCTIONAL_ONLY:-0} == 0 ]]; then
    mem_kib=$(awk '$1 == "MemTotal:" { print $2 }' /proc/meminfo)
    if [[ $(nproc) != 1 ]] || (( mem_kib < 1800 * 1024 )); then
        fail 'microvm-host qualification requires one vCPU and at least 2 GiB configured RAM'
    fi
    [[ $(findmnt -n -o SOURCE -T /) != "$(findmnt -n -o SOURCE -T "$work")" ]] \
        || fail 'results and node data must use the separate 8 GiB data disk'
    jq -e '[.blockdevices[] | select(.type == "disk" and .size == 8589934592)] | length >= 2' "$work/disks.json" >/dev/null \
        || fail 'microvm-host qualification requires separate 8 GiB OS and data disks'
    [[ $(wc -l < "$work/swaps.txt") -eq 1 ]] || fail 'microvm-host qualification requires swap to be disabled'
    printf 'microvm-host\n' > "$work/fixture-profile.txt"
else
    printf 'functional-only\n' > "$work/fixture-profile.txt"
fi
python3 - <<'PY' > "$work/kvm.json"
import fcntl
import json
import os
import stat

device = os.open("/dev/kvm", os.O_RDWR | os.O_NOFOLLOW)
try:
    if not stat.S_ISCHR(os.fstat(device).st_mode):
        raise SystemExit("real /dev/kvm character device required")
    api = fcntl.ioctl(device, 0xAE00, 0)
    if api != 12:
        raise SystemExit(f"unexpected KVM API version: {api}")
    vm = fcntl.ioctl(device, 0xAE01, 0)
    os.close(vm)
    print(json.dumps({"apiVersion": api, "createVm": True}))
finally:
    os.close(device)
PY
check real-kvm

start_agent() {
    local log=$1
    LITEK8S_TOKEN=$(<"$api_dir/agent-token") "$lk" agent --join "$endpoint" --node-name "$node" --node-ip "$node_ip" \
        --node-dir "$node_dir" --runtime=crun --no-wireguard --enable-microvm \
        --microvm-assets "$assets" --microvm-helper "$helper" > "$work/$log" 2>&1 &
    agent_pid=$!
}

"$lk" apiserver --listen "$node_ip:$api_port" --node-ip "$node_ip" --advertise-address "$node_ip" \
    --no-node --runtime=crun --no-wireguard --data-dir "$api_dir" --kubeconfig "$KUBECONFIG" \
    --cluster-dns "$node_ip:53" --in-cluster-port=0 > "$work/apiserver.log" 2>&1 &
api_pid=$!
deadline=$((SECONDS + 60))
until [[ -s $KUBECONFIG && -s $api_dir/agent-token ]]; do
    kill -0 "$api_pid" || fail 'API server exited before writing scoped credentials'
    (( SECONDS < deadline )) || fail 'timed out waiting for the fixture API kubeconfig'
    sleep 1
done
context=$(kubectl --kubeconfig "$KUBECONFIG" config current-context)
[[ -n $context && $(k config view --minify -o jsonpath='{.clusters[0].cluster.server}') == "$endpoint" ]] \
    || fail 'kubeconfig does not target this fixture API server'
deadline=$((SECONDS + 60))
until k get --raw /readyz > "$work/readyz.txt" 2> "$work/readyz-error.txt"; do
    kill -0 "$api_pid" || fail 'API server exited before readiness'
    (( SECONDS < deadline )) || fail 'fixture API server did not become ready'
    sleep 1
done
start_agent agent-initial.log
deadline=$((SECONDS + 90))
until k get node "$node" -o json > "$work/node-initial.json" 2> "$work/node-startup-error.txt" && \
      jq -e 'any(.status.conditions[]?; .type == "Ready" and .status == "True")' "$work/node-initial.json" >/dev/null; do
    kill -0 "$agent_pid" || fail 'microVM-enabled node agent exited before readiness'
    (( SECONDS < deadline )) || fail 'microVM-enabled node agent did not become ready'
    sleep 1
done
[[ $(k get nodes -o json | jq -er '.items | length') == 1 ]] || fail 'fixture unexpectedly has more than one node'
check bundled-agent-enrollment
snapshot idle-start
sleep 1
snapshot idle-end

# Eligibility is administered by the fixture's API client after node startup.
k label node "$node" "$label=true"
k create namespace "$namespace"
namespace_created=1
if (( shared_only )); then
    harness_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
    # shellcheck source=bench/spec15-shared.sh
    source "$harness_dir/spec15-shared.sh"
    exit 0
fi
cat > "$work/runtimeclass.yaml" <<YAML
apiVersion: node.k8s.io/v1
kind: RuntimeClass
metadata: {name: microvm}
handler: microvm
overhead:
  podFixed: {cpu: 20m, memory: 8Mi}
scheduling:
  nodeSelector: {$label: "true"}
YAML
k create -f "$work/runtimeclass.yaml"

process_request=4
process_limit=16
if (( capacity_only )); then
    # Reserve all but 480 MiB in the scheduler without consuming it. This
    # fits one 320 MiB host budget and leaves too little room for two.
    allocatable=$(jq -er '.status.allocatable.memory | tostring | capture("^(?<n>[0-9]+)(?<u>Ki|Mi|Gi)?$") |
        ((.n | tonumber) * ({"Ki":1024, "Mi":1048576, "Gi":1073741824, "":1}[.u // ""]) / 1048576 | floor)' "$work/node-initial.json")
    (( allocatable > 480 )) || fail 'insufficient allocatable memory for capacity test'
    process_request=$((allocatable - 480))
    process_limit=$process_request
fi
cat > "$work/process.yaml" <<YAML
apiVersion: v1
kind: Pod
metadata: {name: process, labels: {app: process}}
spec:
  automountServiceAccountToken: false
  terminationGracePeriodSeconds: 2
  containers:
  - name: app
    image: $image
    imagePullPolicy: IfNotPresent
    command: [sh, -ec, 'printf "process\n" > /tmp/index.html; exec httpd -f -p 8080 -h /tmp']
    resources: {requests: {cpu: 10m, memory: ${process_request}Mi}, limits: {cpu: 100m, memory: ${process_limit}Mi}}
    readinessProbe: {httpGet: {path: /, port: 8080}, periodSeconds: 1}
---
apiVersion: v1
kind: Service
metadata: {name: process}
spec:
  selector: {app: process}
  ports: [{port: 8080, targetPort: 8080}]
YAML
process_started=$SECONDS
p create -f "$work/process.yaml"
p wait --request-timeout=125s --for=condition=Ready pod/process --timeout=120s
printf 'process\t%s\n' "$((SECONDS - process_started))" > "$work/time-to-ready.tsv"

make_vm() {
    local name=$1 host_port service_type=ClusterIP
    case $name in
        vm-a) host_port=21816; service_type=NodePort ;;
        vm-b) host_port=21817 ;;
        *) fail "unexpected VM fixture name $name" ;;
    esac
    cat <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $name, labels: {app: $name}}
spec:
  runtimeClassName: microvm
  automountServiceAccountToken: false
  terminationGracePeriodSeconds: 2
  securityContext: {fsGroup: 2345}
  initContainers:
  - name: init
    image: $image
    imagePullPolicy: IfNotPresent
    command: [sh, -ec, 'mkdir -p /state/web /ram/local; echo $name > /state/web/index.html; echo loopback-$name > /ram/local/index.html; echo init-$name']
    resources: {requests: {cpu: 20m, memory: 4Mi}, limits: {cpu: 100m, memory: 16Mi}}
    volumeMounts: [{name: state, mountPath: /state}, {name: ram, mountPath: /ram}]
  - name: native-sidecar
    restartPolicy: Always
    image: $image
    imagePullPolicy: IfNotPresent
    command: [httpd, -f, -p, '127.0.0.1:18081', -h, /ram-local]
    resources: {requests: {cpu: 10m, memory: 4Mi}, limits: {cpu: 50m, memory: 12Mi}}
    readinessProbe: {exec: {command: [wget, -T, "2", -qO-, 'http://127.0.0.1:18081/']}, periodSeconds: 1}
    volumeMounts:
    - {name: ram, mountPath: /ram-local, subPath: local, readOnly: true}
    - {name: state, mountPath: /scoped-web, subPath: web, readOnly: true}
  containers:
  - name: app
    image: $image
    imagePullPolicy: IfNotPresent
    ports: [{containerPort: 8080, hostPort: $host_port}]
    env: [{name: PAYLOAD, value: $name}]
    lifecycle:
      postStart: {exec: {command: [sh, -ec, 'echo start >> /state/hooks']}}
      preStop: {exec: {command: [sh, -ec, 'echo stop >> /state/hooks']}}
    command:
    - sh
    - -ec
    - |
      test "\$(cat /ram/local/index.html)" = "loopback-\$PAYLOAD"
      echo "app-started-\$PAYLOAD"
      httpd -f -p 8080 -h /state/web &
      server=\$!
      trap 'kill "\$server" 2>/dev/null || true' EXIT
      until [ -f /state/restart ]; do
          if [ -f /state/oom ]; then
              rm /state/oom
              # Retain 48 MiB in PID 1 of this 20 MiB container.
              data=\$(head -c 50331648 /dev/zero | tr '\\000' a)
              exit 42
          fi
          kill -0 "\$server"
          sleep 1
      done
      rm /state/restart
      echo "intentional-restart-\$PAYLOAD"
      exit 23
    resources: {requests: {cpu: 85m, memory: 8Mi}, limits: {cpu: 350m, memory: 20Mi}}
    readinessProbe: {httpGet: {path: /, port: 8080}, periodSeconds: 1}
    volumeMounts:
    - {name: state, mountPath: /state}
    - {name: ram, mountPath: /ram}
    - {name: projected, mountPath: /config}
    - {name: projected, mountPath: /original-version, subPath: version}
  volumes:
  - name: projected
    projected:
      sources:
      - configMap: {name: vm-config}
      - secret: {name: vm-secret}
      - serviceAccountToken: {path: token, audience: spec15-fixture, expirationSeconds: 600}
      - downwardAPI:
          items: [{path: pod, fieldRef: {fieldPath: metadata.name}}]
  - {name: state, emptyDir: {}}
  - {name: ram, emptyDir: {medium: Memory, sizeLimit: 4Mi}}
---
apiVersion: v1
kind: Service
metadata: {name: $name}
spec:
  type: $service_type
  selector: {app: $name}
  ports: [{port: 8080, targetPort: 8080}]
YAML
}

p create configmap vm-config --from-literal=version=first
p create secret generic vm-secret --from-literal=marker=initial
pod_json() { p get pod "$1" -o json; }
app_instance() { jq -er '.status.containerStatuses[] | select(.name == "app") | .containerID'; }
process_instance=$(pod_json process | app_instance)
[[ $process_instance == crun://* ]] || fail 'default Pod does not use the crun runtime'
host_boot=$(cat /proc/sys/kernel/random/boot_id)
[[ $(p exec process -- cat /proc/sys/kernel/random/boot_id) == "$host_boot" ]] \
    || fail 'default Pod is not sharing the node kernel'
printf '%s\n' "$process_instance" > "$work/process-instance.txt"

capture_vm() {
    local pod=$1 target=$2 object uid record id group pid start_time boot ip tap item found=0
    local records=("$node_dir"/microvm/*.json)
    [[ -f ${records[0]} ]] || fail 'the microVM runtime journal has no sandbox records'
    object=$(pod_json "$pod")
    uid=$(jq -er '.metadata.uid' <<< "$object")
    ip=$(jq -er '.status.podIP' <<< "$object")
    record=$(jq -ces --arg uid "$uid" '[.[] | select(.pod_uid == $uid and .phase == "Ready")] | select(length == 1) | .[0]' "${records[@]}")
    id=$(jq -er '.id | select(test("^[0-9a-f]{32}$"))' <<< "$record")
    boot=$(p exec "$pod" -c app -- cat /proc/sys/kernel/random/boot_id)
    [[ -n $boot && $boot != "$host_boot" && $boot == "$(jq -er .boot_id <<< "$record")" ]] \
        || fail "$pod did not report the boot identity of an independent guest kernel"
    [[ $(app_instance <<< "$object") == microvm://vm-"$id".* ]] || fail "$pod has no microVM-owned container ID"
    [[ $ip == "$(jq -er .address <<< "$record")" && $(cat "$node_dir/crun/ipam/$ip") == "microvm-$id" ]] \
        || fail "$pod does not own its leased Pod IP"
    group=/sys/fs/cgroup/litek8s/microvms/$id
    read -r pid < "$group/cgroup.procs"
    [[ $pid =~ ^[1-9][0-9]*$ ]] && [[ $(wc -l < "$group/cgroup.procs") -eq 1 ]] \
        || fail "$pod does not have one VMM process in its own cgroup"
    cmp -s "/proc/$pid/exe" "$helper" || fail "$pod is running a different VMM executable"
    start_time=$(python3 - "$pid" <<'PY'
import pathlib
import sys

stat = pathlib.Path(f"/proc/{sys.argv[1]}/stat").read_text()
print(stat.rsplit(") ", 1)[1].split()[19])
PY
)
    for item in /proc/"$pid"/fd/*; do
        case $(readlink "$item" 2>/dev/null || true) in
            'anon_inode:kvm-vm'|'anon_inode:[kvm-vm]') found=1; break ;;
        esac
    done
    (( found == 1 )) || fail "$pod's VMM has no hardware KVM VM descriptor"
    tap=lkv${id:0:12}
    [[ $(cat "/sys/class/net/$tap/ifalias") == "litek8s-microvm:$id" ]] || fail "$pod does not own its TAP"
    [[ $(cat "$group/memory.max") == "$(jq -er .budget.host_memory_bytes <<< "$record")" ]] \
        || fail "$pod's recorded host memory budget differs from the enforced cgroup limit"
    jq -n --arg uid "$uid" --arg id "$id" --arg boot "$boot" --arg pid "$pid" --arg start "$start_time" \
        --arg ip "$ip" --arg tap "$tap" '{uid:$uid,id:$id,boot:$boot,pid:$pid,start:$start,ip:$ip,tap:$tap}' > "$target"
    printf '%s\n' "$record" > "$target.journal"
    printf '%s\n' "$object" > "$target.pod"
}

assert_read_only_export() {
    local evidence=$1 id pid qualified attempt slot mountpoint
    id=$(jq -er .id "$evidence")
    pid=$(jq -er .pid "$evidence")
    qualified=$(jq -er '.status.initContainerStatuses[] | select(.name == "native-sidecar") | .containerID' "$evidence.pod")
    [[ $qualified == "microvm://vm-$id."* ]] || fail 'sidecar is not owned by its recorded microVM'
    attempt=${qualified#"microvm://vm-$id."}
    [[ $attempt =~ ^[0-9a-f]{32}$ ]] || fail 'invalid sidecar attempt ID'
    slot=$(jq -er --arg attempt "$attempt" '[.attempts[$attempt].launch.spec.mounts[] |
        select(.target == "/scoped-web" and .read_only == true) | .source.Bind | select(test("^mounts/[0-9]+$"))]
        | select(length == 1) | .[0]' "$evidence.journal") || fail 'missing read-only host subPath in the sidecar journal'
    mountpoint=/export/$id/$attempt/$slot
    python3 - "$pid" "$mountpoint" <<'PY'
from pathlib import Path
import sys

pid, target = sys.argv[1:]
records = (Path("/proc") / pid / "mountinfo").read_text().splitlines()
matches = [record for record in records if record.split()[4] == target]
if len(matches) != 1:
    raise SystemExit(f"expected one owned VMM mount at {target}, got {len(matches)}")
flags = set(matches[0].split()[5].split(","))
required = {"ro", "nosuid", "nodev", "noexec"}
if not required <= flags:
    raise SystemExit(f"{target} is missing mount flags: {sorted(required - flags)}")
print(matches[0])
PY
}

assert_removed() {
    local id=$1 ip=$2 tap=lkv${1:0:12} deadline=$((SECONDS + 30))
    # API deletion can finish before the agent observes it. Require all
    # resources to disappear before the next test can reuse an address.
    while [[ -e /run/litek8s/microvm/$id || -e $node_dir/microvm/scratch/$id || -d /sys/fs/cgroup/litek8s/microvms/$id \
        || -e /sys/class/net/$tap || -e $node_dir/crun/ipam/$ip ]]; do
        (( SECONDS < deadline )) || fail "VM $id deletion left an owned run directory, scratch directory, cgroup, TAP or IP lease"
        sleep 0.2
    done
}

interrupt_guest_boot() {
    local uid deadline file candidate id ip group found=0
    cat > "$work/interrupted.yaml" <<YAML
apiVersion: v1
kind: Pod
metadata: {name: interrupted}
spec:
  runtimeClassName: microvm
  automountServiceAccountToken: false
  containers:
  - name: app
    image: $image
    imagePullPolicy: IfNotPresent
    command: [sleep, "120"]
    resources: {requests: {cpu: 50m, memory: 4Mi}, limits: {cpu: 350m, memory: 16Mi}}
YAML
    uid=$(p create -f "$work/interrupted.yaml" -o jsonpath='{.metadata.uid}')
    deadline=$((SECONDS + 30))
    while (( SECONDS < deadline )); do
        for file in "$node_dir"/microvm/*.json; do
            [[ -f $file ]] || continue
            candidate=$(jq -ce --arg uid "$uid" 'select(.pod_uid == $uid and .phase == "Preparing" and .address != null)' "$file") || continue
            id=$(jq -er '.id | select(test("^[0-9a-f]{32}$"))' <<< "$candidate")
            group=/sys/fs/cgroup/litek8s/microvms/$id
            [[ -r $group/cgroup.events ]] || continue
            grep -Fxq 'populated 1' "$group/cgroup.events" || continue
            ip=$(jq -er .address <<< "$candidate")
            frozen_cgroup=$group
            printf '1\n' > "$group/cgroup.freeze"
            jq -e --arg uid "$uid" 'select(.pod_uid == $uid and .phase == "Preparing")' "$file" > "$work/interrupted-record.json" \
                || fail 'the guest became ready before the interrupted-boot test froze it'
            found=1
            break 2
        done
        sleep 0.03
    done
    (( found == 1 )) || fail 'the interrupted-boot test never observed a live VMM in Preparing'
    deadline=$((SECONDS + 3))
    until grep -Fxq 'frozen 1' "$group/cgroup.events"; do
        (( SECONDS < deadline )) || fail 'the booting VM cgroup did not freeze'
        sleep 0.05
    done
    cat "$group/cgroup.events" > "$work/interrupted-cgroup.events"
    # Waiting for the full 240 s boot timeout would also stall other VMs.
    local started=$SECONDS
    deadline=$((started + 60))
    p delete pod interrupted --grace-period=1 --wait=false
    p wait --for=delete --request-timeout=65s --timeout=60s pod/interrupted
    until [[ ! -e /run/litek8s/microvm/$id && ! -d $group && ! -e /sys/class/net/lkv${id:0:12}
        && ! -e $node_dir/crun/ipam/$ip ]]; do
        (( SECONDS < deadline )) || fail 'the interrupted VM still holds its endpoint or address after teardown'
        sleep 0.2
    done
    (( SECONDS <= deadline )) || fail 'interrupted boot exceeded the cancellation budget'
    printf 'interrupted-delete\t%s\n' "$((SECONDS - started))" >> "$work/teardown-seconds.tsv"
    frozen_cgroup=''
    check interrupted-boot-releases-tap-cgroup-and-ip
}

if (( capacity_only )); then
    make_vm vm-a > "$work/vm-a.yaml"
    vm_started=$SECONDS
    p create -f "$work/vm-a.yaml"
    p wait --request-timeout=245s --for=condition=Ready pod/vm-a --timeout=240s
    printf 'single-microvm-pod\t%s\n' "$((SECONDS - vm_started))" >> "$work/time-to-ready.tsv"
    capture_vm vm-a "$work/first.json"
    snapshot capacity-ready
    jq -e '.budget.memory_mib == 256 and .budget.host_memory_bytes == 335544320' "$work/first.json.journal" >/dev/null
    check capacity-guest-ready
    make_vm vm-b > "$work/vm-b.yaml"
    p create -f "$work/vm-b.yaml"
    deadline=$((SECONDS + 60))
    until pod_json vm-b > "$work/second-pending.json" && jq -e '
        (.spec.nodeName // "") == "" and any(.status.conditions[]?;
        .type == "PodScheduled" and .status == "False" and .reason == "Unschedulable"
        and (.message | contains("Insufficient memory")))' "$work/second-pending.json" >/dev/null; do
        (( SECONDS < deadline )) || fail 'scheduler did not hold the second dedicated VM for insufficient memory'
        sleep 1
    done
    capture_vm vm-a "$work/retained.json"
    cmp -s "$work/first.json" "$work/retained.json" || fail 'capacity rejection disrupted the first guest'
    check capacity-rejects-overcommit
    p delete pod vm-a --request-timeout=95s --timeout=90s
    p wait --request-timeout=245s --for=condition=Ready pod/vm-b --timeout=240s
    capture_vm vm-b "$work/second.json"
    jq -es '.[0].id != .[1].id and .[0].boot != .[1].boot' "$work/first.json" "$work/second.json" >/dev/null
    p delete pod vm-b --request-timeout=95s --timeout=90s
    for member in first second; do
        assert_removed "$(jq -er .id "$work/$member.json")" "$(jq -er .ip "$work/$member.json")"
    done
    check capacity-recovers-released-capacity
    if [[ $interrupt_boot == 1 ]]; then interrupt_guest_boot; fi
    k delete namespace "$namespace" --request-timeout=125s --timeout=120s
    namespace_created=0
    printf 'Reserved capacity checks passed. Full two-VM qualification requires a separate run.\n'
    exit 0
fi

vm_started=$SECONDS
for pod in vm-a vm-b; do
    make_vm "$pod" > "$work/$pod.yaml"
    p create -f "$work/$pod.yaml"
done
p wait --request-timeout=545s --for=condition=Ready pod/vm-a pod/vm-b --timeout=540s
printf 'both-microvm-pods\t%s\n' "$((SECONDS - vm_started))" >> "$work/time-to-ready.tsv"

for pod in vm-a vm-b; do
    capture_vm "$pod" "$work/$pod.initial.json"
    jq -e 'any(.status.initContainerStatuses[]; .name == "init" and .state.terminated.exitCode == 0)
        and any(.status.initContainerStatuses[]; .name == "native-sidecar" and .ready == true and .state.running != null)
        and any(.status.containerStatuses[]; .name == "app" and .ready == true and .state.running != null)' \
        "$work/$pod.initial.json.pod" >/dev/null
    p logs "$pod" -c init | tee "$work/$pod.init.log" | grep -Fx "init-$pod"
    p logs "$pod" -c app | tee "$work/$pod.app-initial.log" | grep -Fx "app-started-$pod"
    [[ $(p exec "$pod" -c app -- stat -f -c %T /ram) == tmpfs ]] || fail "$pod memory emptyDir is not tmpfs"
    [[ $(p exec "$pod" -c app -- df -k /ram | awk 'NR == 2 {print $2}') == 4096 ]] || fail "$pod memory emptyDir did not honor its sizeLimit"
    [[ $(p exec "$pod" -c app -- stat -c %g /ram/local/index.html) == 2345 ]] || fail "$pod memory emptyDir did not inherit fsGroup"
    [[ $(p exec "$pod" -c native-sidecar -- cat /ram-local/index.html) == "loopback-$pod" ]] || fail "$pod sidecar did not read the memory subPath"
    [[ $(p exec "$pod" -c native-sidecar -- cat /scoped-web/index.html) == "$pod" ]] || fail "$pod sidecar did not read the scoped disk subPath"
    if p exec "$pod" -c native-sidecar -- touch /ram-local/write-test > "$work/$pod.ram-read-only.log" 2>&1; then
        fail "$pod sidecar could write its read-only memory subPath"
    fi
    grep -Fq 'Read-only file system' "$work/$pod.ram-read-only.log" || fail "$pod did not reject the write to its read-only mount"
    assert_read_only_export "$work/$pod.initial.json" > "$work/$pod.read-only-export.mountinfo"
done
jq -es '.[0] as $a | .[1] as $b | ($a.id != $b.id and $a.boot != $b.boot and $a.pid != $b.pid and $a.ip != $b.ip)' \
    "$work/vm-a.initial.json" "$work/vm-b.initial.json" >/dev/null
check independent-vm-sandboxes-and-container-lifecycle
check host-read-only-export-mount-flags

# shellcheck disable=SC2016 # Resolve the projected files inside the guest.
p exec vm-a -c app -- sh -ec '
    test "$(cat /config/pod)" = vm-a
    test "$(cat /config/version)" = first
    test "$(cat /config/marker)" = initial
    test "$(cat /original-version)" = first
    ! touch /config/should-fail
'
# Compare digests in the guest so neither recorded output nor the API
# server's exec arguments contain a bearer token.
token_digest() {
    p exec vm-a -c app -- sh -ec 'test -s /config/token && sha256sum /config/token' | cut -d ' ' -f1
}
previous_token=$(token_digest)
[[ $previous_token =~ ^[0-9a-f]{64}$ ]] || fail 'missing projected service account token'
p patch configmap vm-config --type=merge -p '{"data":{"version":"second"}}'
p patch secret vm-secret --type=merge -p '{"data":{"marker":"cm90YXRlZA=="}}'
deadline=$((SECONDS + 90))
# shellcheck disable=SC2016 # Resolve the projected files inside the guest.
until p exec vm-a -c app -- sh -ec '
    test "$(cat /config/version)" = second
    test "$(cat /config/marker)" = rotated
    test "$(cat /original-version)" = first
'; do
    (( SECONDS < deadline )) || fail 'projected files did not rotate while the subPath stayed pinned'
    sleep 1
done
[[ $(pod_json vm-a | app_instance) == "$(app_instance < "$work/vm-a.initial.json.pod")" ]] \
    || fail 'projected data update replaced the container'
current_token=$(token_digest)
[[ $current_token =~ ^[0-9a-f]{64}$ && $current_token != "$previous_token" ]] \
    || fail 'projected service account token did not rotate when the volume was refreshed'
check projected-files-rotate-and-subpath-stays-pinned

# The guest enforces container limits independently of the VMM cgroup.
[[ $(p exec vm-a -c app -- cat /sys/fs/cgroup/memory.max) == 20971520 ]] || fail 'app memory limit was not enforced in the guest'
read -r quota period < <(p exec vm-a -c app -- cat /sys/fs/cgroup/cpu.max)
if [[ ! $quota =~ ^[1-9][0-9]*$ || ! $period =~ ^[1-9][0-9]*$ ]] || (( quota * 1000 != period * 350 )); then
    fail 'app CPU quota was not enforced in the guest'
fi
deadline=$((SECONDS + 90))
until k get --raw "/apis/metrics.k8s.io/v1beta1/namespaces/$namespace/pods/vm-a" > "$work/pod-metrics.json" \
    && jq -e 'any(.containers[]?; .name == "app" and .usage.cpu != null and .usage.memory != null)' "$work/pod-metrics.json" >/dev/null \
    && k get --raw '/prometheus/api/v1/query?query=litek8s_microvm_memory_working_set_bytes' > "$work/vmm-metrics.json" \
    && jq -e --arg a "$(jq -er .id "$work/vm-a.initial.json")" --arg b "$(jq -er .id "$work/vm-b.initial.json")" \
        '[.data.result[]? | select((.value[1] | tonumber) > 0) | .metric.vm_id] | sort == ([$a,$b] | sort)' "$work/vmm-metrics.json" >/dev/null; do
    (( SECONDS < deadline )) || fail 'missing separate guest container or host VM metrics'
    sleep 2
done
check guest-limits-and-separate-host-metrics

vm_a_ip=$(jq -er .ip "$work/vm-a.initial.json")
vm_b_ip=$(jq -er .ip "$work/vm-b.initial.json")
process_ip=$(pod_json process | jq -er .status.podIP)
service_ip=$(p get service vm-a -o jsonpath='{.spec.clusterIP}')
[[ -n $service_ip && $service_ip != None && $service_ip != "$vm_a_ip" ]] || fail 'VM Service did not receive a distinct ClusterIP'
expect_http() {
    local source=$1 address=$2 expected=$3 reply
    reply=$(p exec "$source" -c app -- wget -T 5 -qO- "http://$address:8080/")
    [[ $reply == "$expected" ]] || fail "$source received unexpected HTTP content from $address"
}
expect_http process "$vm_a_ip" vm-a
expect_http vm-a "$process_ip" process
expect_http vm-a "$vm_b_ip" vm-b
expect_http vm-b "$vm_a_ip" vm-a
expect_http vm-b "$service_ip" vm-a
expect_http process "vm-a.$namespace.svc.cluster.local" vm-a
check routable-pod-service-and-dns-traffic

node_port=$(p get service vm-a -o json | jq -er '.spec.ports[0].nodePort | select(. > 0)')
expect_node_http() {
    local port=$1 expected=$2 reply
    reply=$(p exec process -c app -- wget -T 5 -qO- "http://$node_ip:$port/")
    [[ $reply == "$expected" ]] || fail "node port $port did not reach $expected"
}
expect_node_http "$node_port" vm-a
expect_node_http 21816 vm-a
expect_node_http 21817 vm-b
check hostport-and-nodeport

# Check the public version endpoint without sending a service-account token.
# The fixture disables the extra port-443 listener. Use the Service IP and
# its advertised port so the request traverses the ClusterIP dataplane.
api_service=$(k get svc kubernetes -n default -o json | jq -er '.spec | .clusterIP + ":" + (.ports[0].port|tostring)')
p exec vm-b -c app -- wget -T 10 -qO- --no-check-certificate "https://$api_service/version" > "$work/api-version.json"
k get --raw /version > "$work/control-version.json"
jq -es '.[0].gitVersion != null and .[0].gitVersion == .[1].gitVersion' "$work/api-version.json" "$work/control-version.json" >/dev/null
p expose pod vm-a --name=vm-lb --type=LoadBalancer --port=21818 --target-port=8080
deadline=$((SECONDS + 60))
until [[ $(p get service vm-lb -o jsonpath='{.status.loadBalancer.ingress[0].ip}') == "$node_ip" ]] &&
        [[ $(p exec process -c app -- wget -T 3 -qO- "http://$node_ip:21818/") == vm-a ]]; do
    (( SECONDS < deadline )) || fail 'LoadBalancer did not publish the VM workload'
    sleep 1
done
p delete service vm-lb
check guest-api-and-loadbalancer

if p exec vm-b -c app -- wget -T 2 -qO- "http://$vm_a_ip:18081/" > "$work/loopback-direct.log" 2>&1; then
    fail 'the loopback-only sidecar unexpectedly answered on the Pod IP'
fi
p port-forward --address 127.0.0.1 pod/vm-a "$forward_port:18081" > "$work/port-forward.log" 2>&1 &
forward_pid=$!
deadline=$((SECONDS + 25))
until response=$(curl --noproxy '*' -fsS --max-time 2 "http://127.0.0.1:$forward_port/" 2> "$work/port-forward-curl.log"); do
    kill -0 "$forward_pid" || fail 'kubectl port-forward exited before reaching guest loopback'
    (( SECONDS < deadline )) || fail 'port-forward timed out reaching guest loopback'
    sleep 1
done
[[ $response == loopback-vm-a ]] || fail 'port-forward reached an unexpected listener'
grep -Fq "Forwarding from 127.0.0.1:$forward_port" "$work/port-forward.log" || fail 'kubectl did not own the forwarding listener'
stop_job "$forward_pid"
forward_pid=''
check guest-loopback-port-forward

# shellcheck disable=SC2016 # $text expands in the guest shell.
printf 'spec15-stdin\n' | p exec -i vm-a -c app -- sh -ec 'read -r text; printf "%s\n" "$text"' | grep -Fx spec15-stdin
status=0
p exec vm-a -c app -- sh -c 'exit 17' > "$work/exec-exit-status.log" 2>&1 || status=$?
[[ $status == 17 ]] || fail 'microVM exec did not preserve its exit status'
check exec-stdin-and-exit-status
# kubectl only requests a terminal from the server when its own stdin is a TTY.
python3 - "$KUBECONFIG" "$context" "$namespace" > "$work/tty.log" <<'PY'
import fcntl, os, pty, select, signal, struct, subprocess, sys, termios, time

master, slave = pty.openpty()
def size(rows, cols):
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

size(24, 80)
command = """test -t 0 && test -t 1 || exit 1
for expected in '24 80' '37 101'; do
    until [ "$(stty size)" = "$expected" ]; do sleep 0.2; done
    echo "size=$expected"
done"""
args = ["kubectl", "--kubeconfig", sys.argv[1], "--context", sys.argv[2], "--namespace", sys.argv[3],
        "--request-timeout=45s", "exec", "-it", "vm-a", "-c", "app", "--", "sh", "-ec", command]
proc = subprocess.Popen(args, stdin=slave, stdout=slave, stderr=slave)
try:
    deadline = time.monotonic() + 45
    output = b""
    for marker in (b"size=24 80", b"size=37 101"):
        while marker not in output:
            if select.select([master], [], [], 0.25)[0]:
                chunk = os.read(master, 4096)
                sys.stdout.buffer.write(chunk)
                output += chunk
            elif proc.poll() is not None or time.monotonic() >= deadline:
                raise SystemExit(f"missing guest terminal dimensions {marker!r}")
        if marker == b"size=24 80":
            size(37, 101)
            proc.send_signal(signal.SIGWINCH)
    if proc.wait(timeout=10):
        raise SystemExit("guest terminal command failed")
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    os.close(master)
    os.close(slave)
PY
check guest-tty-exec

app_before=$(app_instance < "$work/vm-a.initial.json.pod")
p exec vm-a -c app -- touch /ram/before-restart
# Interpose only on the fixture's private VM socket. Keep existing streams
# connected and drop one successful launch reply before it reaches the agent.
python3 - "$work" "$(jq -er .id "$work/vm-a.initial.json")" <<'PY' &
import asyncio
import ctypes
import json
from pathlib import Path
import signal
import struct
import sys

work = Path(sys.argv[1])
generation = sys.argv[2]
root = Path("/run/litek8s/microvm") / generation
socket = root / "vsock.sock"
backend = root / "fixture.sock"


def swap():
    # RENAME_EXCHANGE avoids a gap in which concurrent RPCs could miss the socket.
    if ctypes.CDLL(None, use_errno=True).renameat2(-100, bytes(socket), -100, bytes(backend), 2):
        raise OSError(ctypes.get_errno(), "exchange fixture socket")


async def control(reader):
    header = await reader.readexactly(4)
    size, = struct.unpack("!I", header)
    if not 5 <= size <= 4 * 1024 * 1024:
        raise ValueError("invalid control size")
    frame = await reader.readexactly(size)
    if frame[:5] != bytes(5):
        raise ValueError("expected control frame")
    return header + frame, json.loads(frame[5:])


async def copy(reader, writer):
    while chunk := await reader.read(65536):
        writer.write(chunk)
        await writer.drain()


async def proxy(client, outgoing):
    guest, incoming = await asyncio.open_unix_connection(backend)
    try:
        incoming.write(await client.readline())
        outgoing.write(await guest.readline())
        frame, request = await control(client)
        incoming.write(frame)
        await incoming.drain()
        if request["type"] == "run_container" and request["sandbox"] == generation:
            frame, reply = await control(guest)
            if reply == {"type": "container", "id": request["id"]}:
                (work / "lost-reply-id").write_text(reply["id"])
                done.set()
                return
            outgoing.write(frame)
        tasks = {asyncio.create_task(copy(client, incoming)), asyncio.create_task(copy(guest, outgoing))}
        try:
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
    finally:
        incoming.close()
        outgoing.close()


async def main():
    global done
    done = asyncio.Event()
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, done.set)
    async with await asyncio.start_unix_server(proxy, backend):
        swap()
        try:
            (work / "proxy-ready").touch()
            await asyncio.wait_for(done.wait(), 120)
        finally:
            swap()
            backend.unlink()


asyncio.run(main())
PY
proxy_pid=$!
deadline=$((SECONDS + 5))
until [[ -e $work/proxy-ready ]]; do
    (( SECONDS < deadline )) || fail 'failed to install the lost-reply fixture'
    sleep 0.05
done
p exec vm-a -c app -- touch /state/restart
deadline=$((SECONDS + 120))
until pod_json vm-a > "$work/vm-a.restart-status.json" && jq -e --arg previous "$app_before" \
    'any(.status.containerStatuses[]?; .name == "app" and .restartCount == 1 and .ready == true and .containerID != $previous)' \
    "$work/vm-a.restart-status.json" >/dev/null; do
    (( SECONDS < deadline )) || fail 'intentional container restart did not produce a new Ready attempt'
    sleep 1
done
wait "$proxy_pid" || fail 'did not observe a successful launch response to drop'
proxy_pid=''
capture_vm vm-a "$work/vm-a.container-restarted.json"
[[ $(app_instance < "$work/vm-a.container-restarted.json.pod") == "microvm://vm-$(jq -er .id "$work/vm-a.initial.json").$(cat "$work/lost-reply-id")" ]] \
    || fail 'retry after a lost container start response replaced the attempt'
check lost-launch-response-adopts-existing-attempt
cmp -s "$work/vm-a.initial.json" "$work/vm-a.container-restarted.json" || fail 'container restart replaced its VM sandbox'
p exec vm-a -c app -- test -f /ram/before-restart
p logs vm-a -c app --previous | tee "$work/vm-a.app-previous.log" | grep -Fx intentional-restart-vm-a
check container-restart-preserves-vm-and-previous-logs
check guest-memory-emptydir-size-ownership-and-shared-lifecycle

snapshot before-agent-restart
stop_job "$agent_pid"
agent_pid=''
k get --raw /readyz > "$work/readyz-agent-stopped.txt"
for pod in vm-a vm-b; do
    pid=$(jq -er .pid "$work/$pod.initial.json")
    cmp -s "/proc/$pid/exe" "$helper" || fail "$pod VMM did not outlive the stopped node agent"
done
start_agent agent-restarted.log
deadline=$((SECONDS + 120))
until reply=$(p exec vm-a -c app -- cat /state/web/index.html 2> "$work/agent-restart-exec.log") && [[ $reply == vm-a ]]; do
    kill -0 "$agent_pid" || fail 'replacement agent exited'
    (( SECONDS < deadline )) || fail 'replacement agent did not recover the VM sandbox'
    sleep 1
done
for pod in vm-a vm-b; do
    capture_vm "$pod" "$work/$pod.agent-restarted.json"
    cmp -s "$work/$pod.initial.json" "$work/$pod.agent-restarted.json" || fail "$pod was not adopted by the restarted agent"
done
[[ $(pod_json process | app_instance) == "$process_instance" ]] || fail 'agent restart did not adopt the crun Pod'
[[ $(app_instance < "$work/vm-a.container-restarted.json.pod") == "$(app_instance < "$work/vm-a.agent-restarted.json.pod")" ]] \
    || fail 'agent restart replaced the current VM container attempt'
expect_http process "vm-a.$namespace.svc.cluster.local" vm-a
check node-agent-restart-adopts-live-sandboxes

# Kill only the disposable generation whose PID, executable and KVM fd
# capture_vm verified. A fresh VM must rebuild its memory-backed init data.
old_id=$(jq -er .id "$work/vm-a.agent-restarted.json")
old_uid=$(jq -er .uid "$work/vm-a.agent-restarted.json")
old_boot=$(jq -er .boot "$work/vm-a.agent-restarted.json")
printf '1\n' > "/sys/fs/cgroup/litek8s/microvms/$old_id/cgroup.kill"
deadline=$((SECONDS + 360))
until pod_json vm-a > "$work/vm-a.recovery-status.json" && jq -e --arg uid "$old_uid" --arg old "$old_id" '
    .metadata.uid == $uid and any(.status.containerStatuses[]?; .name == "app" and .ready == true
        and (.containerID | startswith("microvm://vm-")) and (.containerID | startswith("microvm://vm-" + $old + ".") | not))
    and any(.status.initContainerStatuses[]?; .name == "init" and .state.terminated.exitCode == 0)
    and any(.status.initContainerStatuses[]?; .name == "native-sidecar" and .ready == true)' \
    "$work/vm-a.recovery-status.json" >/dev/null; do
    (( SECONDS < deadline )) || fail 'dedicated guest loss did not recreate the complete Pod'
    sleep 1
done
capture_vm vm-a "$work/vm-a.recovered.json"
[[ $(jq -er .boot "$work/vm-a.recovered.json") != "$old_boot" ]] || fail 'VM loss reused the old boot ID'
[[ $(p exec vm-a -c app -- cat /ram/local/index.html) == loopback-vm-a ]] || fail 'init did not restore memory volume'
p exec vm-a -c app -- test ! -e /ram/before-restart
capture_vm vm-b "$work/vm-b.recovered.json"
cmp -s "$work/vm-b.initial.json" "$work/vm-b.recovered.json" || fail 'VM loss affected an independent Pod'
expect_node_http 21816 vm-a
expect_node_http "$node_port" vm-a
check dedicated-guest-loss-reruns-init

debug_patch=$(jq -nc --arg image "$image" '{spec:{ephemeralContainers:[{
    name:"inspect", image:$image, imagePullPolicy:"IfNotPresent", command:["cat","/proc/sys/kernel/random/boot_id"]
}]}}')
p patch pod vm-b --subresource=ephemeralcontainers --type=merge -p "$debug_patch"
deadline=$((SECONDS + 90))
until pod_json vm-b | jq -e --arg prefix "microvm://vm-$(jq -er .id "$work/vm-b.initial.json")." '
    any(.status.ephemeralContainerStatuses[]?; .name == "inspect" and .state.terminated.exitCode == 0
        and (.containerID | startswith($prefix)))' >/dev/null; do
    (( SECONDS < deadline )) || fail 'ephemeral guest inspection failed'
    sleep 1
done
[[ $(p logs vm-b -c inspect) == "$(jq -er .boot "$work/vm-b.initial.json")" ]] || fail 'ephemeral container ran outside the Pod guest'
check ephemeral-container-in-existing-guest

# Exercise an in-place image edit on the isolated node. The default alternate
# spelling resolves to the same warmed BusyBox content. An offline fixture can
# preload a second compatible image and set SPEC15_UPDATE_IMAGE to its tag.
updated_image=${SPEC15_UPDATE_IMAGE:-${image#docker.io/library/}}
[[ $updated_image != "$image" ]] || fail 'supply a distinct SPEC15_UPDATE_IMAGE for the in-place edit'
before_update=$(app_instance < "$work/vm-b.agent-restarted.json.pod")
[[ $(p exec vm-b -c app -- cat /state/hooks) == start ]] || fail 'expected one postStart before the image update'
p set image pod/vm-b "app=$updated_image"
deadline=$((SECONDS + 120))
until pod_json vm-b > "$work/vm-b.update-status.json" && jq -e --arg old "$before_update" --arg image "$updated_image" '
    .spec.containers[0].image == $image and any(.status.containerStatuses[]?;
    .name == "app" and .ready and .containerID != $old and .state.running != null)' "$work/vm-b.update-status.json" >/dev/null; do
    (( SECONDS < deadline )) || fail 'in-place image update did not start a new Ready container'
    sleep 1
done
capture_vm vm-b "$work/vm-b.updated.json"
cmp -s "$work/vm-b.initial.json" "$work/vm-b.updated.json" || fail 'in-place image update replaced the sandbox'
p exec vm-b -c app -- cat /state/hooks > "$work/vm-b.hooks"
[[ $(cat "$work/vm-b.hooks") == $'start\nstop\nstart' ]] || fail 'unexpected lifecycle hook order during image update'
check in-place-image-update-and-hooks

before_oom=$(app_instance < "$work/vm-b.updated.json.pod")
p exec vm-b -c app -- touch /state/oom
deadline=$((SECONDS + 120))
until pod_json vm-b > "$work/vm-b.oom-status.json" && jq -e --arg old "$before_oom" '
    any(.status.containerStatuses[]?; .name == "app" and .ready and .containerID != $old
        and .lastState.terminated.reason == "OOMKilled" and .lastState.terminated.exitCode == 137)' \
        "$work/vm-b.oom-status.json" >/dev/null; do
    (( SECONDS < deadline )) || fail 'guest cgroup OOM did not produce a Ready replacement and OOMKilled status'
    sleep 1
done
capture_vm vm-b "$work/vm-b.after-oom.json"
cmp -s "$work/vm-b.initial.json" "$work/vm-b.after-oom.json" || fail 'container OOM replaced its VM'
check guest-oom-retains-sandbox

snapshot before-delete
p delete pod vm-a vm-b --request-timeout=125s --grace-period=2 --timeout=120s
for pod in vm-a vm-b; do
    id=$(jq -er .id "$work/$pod.initial.json")
    ip=$(jq -er .ip "$work/$pod.initial.json")
    assert_removed "$id" "$ip"
done
assert_removed "$(jq -er .id "$work/vm-a.recovered.json")" "$(jq -er .ip "$work/vm-a.recovered.json")"
expect_http process "127.0.0.1" process
for port in 21816 21817; do
    if p exec process -c app -- wget -T 2 -qO- "http://$node_ip:$port/" > "$work/retired-port-$port.log" 2>&1; then
        fail "deleted VM still serves hostPort $port"
    fi
done
expect_http process "127.0.0.1" process
check owned-teardown-releases-tap-cgroup-and-ip

cat > "$work/unsupported.yaml" <<YAML
apiVersion: v1
kind: Pod
metadata: {name: unsupported}
spec:
  runtimeClassName: microvm
  hostNetwork: true
  automountServiceAccountToken: false
  containers: [{name: app, image: $image, command: [sleep, "60"]}]
YAML
if p create -f "$work/unsupported.yaml" > "$work/unsupported-result.txt" 2>&1; then
    deadline=$((SECONDS + 45))
    until pod_json unsupported > "$work/unsupported-status.json" && jq -e '
        any(.status.containerStatuses[]?; (.state.waiting.message // "") | test("hostNetwork"))' \
        "$work/unsupported-status.json" >/dev/null; do
        (( SECONDS < deadline )) || fail 'unsupported hostNetwork did not produce a field-specific rejection'
        sleep 1
    done
    jq -e '.status.phase == "Pending" and all(.status.containerStatuses[]?; (.containerID // "") == "")' \
        "$work/unsupported-status.json" >/dev/null
    p delete pod unsupported --grace-period=1 --timeout=50s
else
    grep -Fq hostNetwork "$work/unsupported-result.txt" || fail 'unsupported Pod failed for an unrelated reason'
fi
check unsupported-host-request-fails-closed

cat > "$work/attach.yaml" <<YAML
apiVersion: v1
kind: Pod
metadata: {name: attach-check}
spec:
  runtimeClassName: microvm
  restartPolicy: Never
  automountServiceAccountToken: false
  containers:
  - name: app
    image: $image
    imagePullPolicy: IfNotPresent
    stdin: true
    stdinOnce: true
    command: [sh, -ec, 'IFS= read -r input; printf "attach-echo:%s\n" "\$input"; sleep 1']
    resources: {requests: {cpu: 40m, memory: 4Mi}, limits: {cpu: 150m, memory: 16Mi}}
YAML
p create -f "$work/attach.yaml"
p wait --for=condition=Ready pod/attach-check --request-timeout=185s --timeout=180s
capture_vm attach-check "$work/attach.initial.json"
printf 'spec15-live-input\n' | p attach pod/attach-check -i -c app --request-timeout=45s \
    > "$work/attach-output.log" 2> "$work/attach-stderr.log"
grep -Fxq 'attach-echo:spec15-live-input' "$work/attach-output.log" || fail 'microVM attach did not relay stdin and live output'
p delete pod attach-check --request-timeout=95s --timeout=90s
assert_removed "$(jq -er .id "$work/attach.initial.json")" "$(jq -er .ip "$work/attach.initial.json")"
check guest-attach-stdin-and-live-output

harness_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=bench/spec15-images.sh
source "$harness_dir/spec15-images.sh"
# shellcheck source=bench/spec15-controllers.sh
source "$harness_dir/spec15-controllers.sh"

if [[ $interrupt_boot == 1 ]]; then interrupt_guest_boot; fi
k delete namespace "$namespace" --request-timeout=125s --timeout=120s
namespace_created=0

expected=(real-kvm bundled-agent-enrollment independent-vm-sandboxes-and-container-lifecycle host-read-only-export-mount-flags
    projected-files-rotate-and-subpath-stays-pinned guest-limits-and-separate-host-metrics routable-pod-service-and-dns-traffic hostport-and-nodeport guest-api-and-loadbalancer guest-loopback-port-forward exec-stdin-and-exit-status guest-tty-exec
    lost-launch-response-adopts-existing-attempt container-restart-preserves-vm-and-previous-logs guest-memory-emptydir-size-ownership-and-shared-lifecycle
    node-agent-restart-adopts-live-sandboxes dedicated-guest-loss-reruns-init ephemeral-container-in-existing-guest in-place-image-update-and-hooks guest-oom-retains-sandbox
    owned-teardown-releases-tap-cgroup-and-ip unsupported-host-request-fails-closed guest-attach-stdin-and-live-output
    authenticated-image-pull-whiteouts-and-cache dedicated-deployment dedicated-statefulset dedicated-daemonset dedicated-job)
if [[ $interrupt_boot == 1 ]]; then expected+=(interrupted-boot-releases-tap-cgroup-and-ip); fi
printf '%s\n' "${expected[@]}" > "$work/expected-checks.txt"
cmp -s "$work/expected-checks.txt" "$work/checks.txt" || fail 'one or more required fixture checks did not run'
printf 'All %s dedicated microVM fixture checks passed. Evidence at %s\n' "${#expected[@]}" "$work"
