#!/usr/bin/env bash
# Run as root on a disposable Linux node with the small-host fixture.
# Private proc bind mounts and a small tmpfs exercise the real agent sampler
# without exhausting the host's memory, data disk or PID space.
set -euo pipefail
umask 077
lk=${1:?usage: bench/node-pressure-e2e.sh /absolute/path/to/litek8s}
[[ $(uname -s) == Linux && $EUID == 0 && $lk == /* && -x $lk ]]
for tool in kubectl jq unshare mount ip crun iptables-restore; do command -v "$tool" >/dev/null; done
if [[ ${2:-} != --private ]]; then
    exec unshare --mount --net --propagation private -- "$0" "$lk" --private
fi
[[ $(readlink /proc/self/ns/mnt) != "$(readlink /proc/1/ns/mnt)" ]]
[[ $(readlink /proc/self/ns/net) != "$(readlink /proc/1/ns/net)" ]]
ip link set lo up
work=$(mktemp -d /tmp/lk-pressure.XXXXXX)
export LITEK8S_HOME=$work/home KUBECONFIG=$work/admin
unset DOCKER_HOST DOCKER_CONTEXT
pid=
cleanup() {
    local rc=$?
    if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    if [[ $rc -ne 0 ]]; then
        echo "Pressure test failed. Private API log at $work/server.log" >&2
    else
        umount "$work/node/logs"
        rm -rf "$work"
    fi
}
trap cleanup EXIT
mkdir -p "$work/node/logs"
mount -t tmpfs -o size=8m,nr_inodes=100 tmpfs "$work/node/logs"
cat /proc/meminfo > "$work/healthy"
sed '/^MemAvailable:/d' "$work/healthy" > "$work/memory"
cat /proc/loadavg > "$work/tasks"
mount --bind "$work/memory" /proc/meminfo
mount --bind "$work/tasks" /proc/loadavg
"$lk" apiserver --listen=127.0.0.1:6443 --node-name=probe --node-ip=127.0.0.1 \
    --node-dir="$work/node" --data-dir="$work/api" --kubeconfig="$KUBECONFIG" --runtime=crun \
    --no-cluster-dns --in-cluster-port=0 --no-wireguard --system-reserved=cpu=25m \
    --kube-reserved=cpu=25m --eviction-reserved=memory=32Mi,ephemeral-storage=4Mi \
    >"$work/server.log" 2>&1 &
pid=$!
k() { kubectl --kubeconfig="$KUBECONFIG" --request-timeout=5s "$@"; }
condition() {
    local expected=$1 state=$2 end=$((SECONDS + ${3:-40}))
    until k get node probe -o json 2>/dev/null | jq -e --arg name "$expected" --arg value "$state" \
            '.status.conditions | any(.type == $name and .status == $value)' >/dev/null; do
        kill -0 "$pid"
        if (( SECONDS >= end )); then echo "Missing $expected=$state" >&2; return 1; fi
        sleep 1
    done
    echo "$expected=$state"
}
lease() { k -n kube-node-lease get lease probe -o jsonpath='{.spec.renewTime}'; }
pod() {
    k create -f - <<YAML
apiVersion: v1
kind: Pod
metadata:
  name: $1
spec:
  automountServiceAccountToken: false
  containers:
  - name: sleeper
    image: example.invalid/never:1
    imagePullPolicy: Never
    resources:
      requests:
        ephemeral-storage: 1Mi
        memory: 1Mi
YAML
}
condition Ready True
condition MemoryPressure Unknown
condition DiskPressure False
condition PIDPressure False
k get node probe -o json | jq -e '.status.allocatable["ephemeral-storage"] == "4194304"' >/dev/null
cat "$work/healthy" > "$work/memory"
condition MemoryPressure False
# The worker creates a sandbox without pulling an image.
pod resident
k wait --for=condition=PodReadyToStartContainers pod/resident --timeout=45s
before=$(lease)
[[ -n $before ]]
sed 's/^MemAvailable:.*/MemAvailable: 1 kB/' "$work/healthy" > "$work/memory"
condition MemoryPressure True
pod pending
k wait --for=jsonpath='{.status.reason}'=Evicted pod/resident --timeout=45s
[[ $(k get pod resident -o jsonpath='{.status.phase}') == Failed ]]
[[ -z $(k get pod pending -o jsonpath='{.spec.nodeName}') ]]
# Trigger byte pressure, then replace it with inode pressure. Hold each
# across a sample, while the control plane and node Lease keep working.
dd if=/dev/zero of="$work/node/logs/bytes" bs=1M count=5 status=none
condition DiskPressure True
for i in {1..98}; do touch "$work/node/logs/inode-$i"; done
rm "$work/node/logs/bytes"
printf '0.0 0.0 0.0 1/%s 1\n' "$(cat /proc/sys/kernel/pid_max)" > "$work/tasks"
condition PIDPressure True
k get --raw /readyz >/dev/null
after=$(lease)
[[ -n $after && $after != "$before" ]]
[[ -z $(k get pod pending -o jsonpath='{.spec.nodeName}') ]]
k get node probe -o json | jq -e '.status.conditions[] | select(.type == "DiskPressure") |
    .message | fromjson | .filesystems | any(.free_inodes < 2)' >/dev/null
hold=${SPEC16_PRESSURE_SECONDS:-0}
[[ "$hold" =~ ^(0|[1-9][0-9]{0,3})$ ]]
if (( hold > 0 )); then
    # No workload starts in this synthetic resource fixture. Sample the API
    # server and embedded worker without charging kubectl or the sampler.
    read_process() {
        kill -0 "$pid"
        awk '/^Pss:/ {print $2}' "/proc/$pid/smaps_rollup"
        awk '{print $14+$15, $22}' "/proc/$pid/stat"
    }
    echo "pressure_clock $(getconf CLK_TCK)"
    start=$SECONDS
    before=$(lease)
    while (( SECONDS < start+hold )); do
        k get --raw /readyz >/dev/null
        k get node probe -o json | jq -e '
            [.status.conditions[] | select(.status=="True") | .type] |
            contains(["MemoryPressure","DiskPressure","PIDPressure"])' >/dev/null
        [[ -z $(k get pod pending -o jsonpath='{.spec.nodeName}') ]]
        echo "pressure_sample $(cut -d' ' -f1 /proc/uptime) $(read_process | paste -sd ' ' -)"
        sleep 2
    done
    after=$(lease)
    [[ -n $after && $after != "$before" ]]
fi
cat "$work/healthy" > "$work/memory"
printf '0.0 0.0 0.0 1/100 1\n' > "$work/tasks"
rm "$work/node/logs"/inode-*
sleep 20
for condition_name in MemoryPressure DiskPressure PIDPressure; do condition "$condition_name" True 2; done
[[ -z $(k get pod pending -o jsonpath='{.spec.nodeName}') ]]
for condition_name in MemoryPressure DiskPressure PIDPressure; do condition "$condition_name" False 90; done
k wait --for=jsonpath='{.spec.nodeName}'=probe pod/pending --timeout=45s
k delete pod pending resident --grace-period=1 --timeout=45s
echo "Pressure eviction, API availability, Lease renewal and stabilized recovery passed"
