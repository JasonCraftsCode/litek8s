#!/usr/bin/env bash
# Run once on a fresh, disposable spec12-cluster.sh bundled fixture.
# This actually reboots lk2. External hosts and HA fixtures are never eligible.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?set BENCH_WORK to this disposable fixture}"
: "${LITEK8S_LOCAL:?set LITEK8S_LOCAL to the checkout CLI}"
: "${REBOOT_IMAGE:?set REBOOT_IMAGE to a pinned BusyBox image available on both workers}"
[[ $BENCH_WORK == /* && ${SPEC12_BUNDLED_HA:-0} == 0 && -x $LITEK8S_LOCAL ]]
[[ $REBOOT_IMAGE =~ ^[a-z0-9./:_-]+@sha256:[a-f0-9]{64}$ ]]
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" LITEK8S_HOME="$BENCH_WORK/client-home"
export DOCKER_HOST="unix://$BENCH_WORK/unused.sock"
unset DOCKER_CONTEXT
k() { kubectl --kubeconfig "$KUBECONFIG" --context litek8s --request-timeout=10s "$@"; }
worker() { "$here/vm.sh" ssh lk2 "$@"; }
verify() {
    spec12_owns "$BENCH_WORK" bundled
    [[ $(kubectl config current-context) == litek8s ]]
    [[ $(k config view --minify -o jsonpath='{.clusters[0].cluster.server}') == "https://127.0.0.1:${SPEC12_API_PORT:-26453}" ]]
    spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"
    local name dir external
    for name in lk1 lk2 lk3; do
        dir="$BENCH_WORK/vms/$name"
        external="BENCH_HOST_$name"
        [[ -z ${!external:-} && ! -e "$dir/target" && ! -L "$dir/target" && -s "$dir/qemu.pid" ]]
        kill -0 "$(cat "$dir/qemu.pid")"
    done
    # shellcheck disable=SC2016 # Resolve the hostname inside the guest.
    worker 'test "$(hostname)" = lk2 && systemctl is-active --quiet spec12-kube &&
        systemctl show -p ExecStart --value spec12-kube | grep -Fq "/var/lib/spec12/kube agent --join="'
}
wait_for() {
    local deadline=$((SECONDS + 150))
    until "$@"; do
        if (( SECONDS >= deadline )); then echo "timeout waiting for $1" >&2; exit 1; fi
        sleep 2
    done
}
verify
trial="$BENCH_WORK/reboot"
mkdir "$trial"
[[ $(k get pods -A -o json | jq '.items | length') == 0 ]]
k get nodes -o json | jq -e '
    [.items[] | select(.spec.unschedulable != true) | .metadata.name] | sort == ["lk1","lk2","lk3"]'
port=$(cat "$BENCH_WORK/vms/lk2/port")
server=$(cat "$BENCH_WORK/vms/lk1/port")
[[ "$port" =~ ^[0-9]+$ && "$server" =~ ^[0-9]+$ ]]
key=$("$here/vm.sh" key)
version=$("$LITEK8S_LOCAL" --version | awk 'NR==1 {print $2}')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
boot=$(worker 'cat /proc/sys/kernel/random/boot_id')
uid=$(k get node lk2 -o jsonpath='{.metadata.uid}')
[[ -n "$uid" && "$boot" =~ ^[0-9a-f-]{36}$ && "$boot" == "$(k get node lk2 -o jsonpath='{.status.nodeInfo.bootID}')" ]]
# Give the bundled fixture the aliases and management metadata normally set
# by cluster apply. Leave the running service and its data directory in place.
worker 'sudo bash -se' <<'SH'
set -eu
alias_path="$(dirname "$(readlink -f /var/lib/spec12)")/reboot-kube"
ln /var/lib/spec12/kube "$alias_path"
ln -s "$alias_path" /usr/local/bin/litek8s
ln -s spec12-kube.service /etc/systemd/system/litek8s-agent.service
systemctl daemon-reload
systemctl is-active --quiet litek8s-agent
SH
jq -n --arg key "$key" --argjson port "$port" --argjson server "$server" '{
    apiVersion:"litek8s.dev/v1", kind:"Cluster", metadata:{name:"litek8s"},
    identityFile:$key, sshOptions:["StrictHostKeyChecking=no","UserKnownHostsFile=/dev/null","IdentitiesOnly=yes"],
    servers:[{ssh:"bench@127.0.0.1", name:"lk1", sshPort:$server}],
    agents:[{ssh:"bench@127.0.0.1", name:"lk2", sshPort:$port}]
}' > "$trial/cluster.json"
k annotate node lk2 cluster.litek8s.dev/name=litek8s cluster.litek8s.dev/role=agent \
    "cluster.litek8s.dev/ssh={\"dest\":\"bench@127.0.0.1\",\"port\":$port}"
k label node lk2 trial=worker
k create -f - <<YAML
apiVersion: policy/v1
kind: PodDisruptionBudget
metadata: {name: reboot}
spec:
  minAvailable: 1
  selector: {matchLabels: {app: reboot}}
---
apiVersion: apps/v1
kind: Deployment
metadata: {name: reboot}
spec:
  replicas: 1
  selector: {matchLabels: {app: reboot}}
  template:
    metadata: {labels: {app: reboot}}
    spec:
      nodeSelector: {trial: worker}
      terminationGracePeriodSeconds: 1
      containers:
      - name: app
        image: $REBOOT_IMAGE
        command: [sh, -ec, 'echo OK >/tmp/index.html; exec httpd -f -p 8080 -h /tmp']
        readinessProbe: {tcpSocket: {port: 8080}, periodSeconds: 1}
YAML
ready() {
    k get pods -l app=reboot -o json | jq -e --argjson count "$1" '
        [.items[] | select(.metadata.deletionTimestamp == null and
            any(.status.conditions[]?; .type == "Ready" and .status == "True"))] | length == $count' >/dev/null
}
upgrade() {
    "$LITEK8S_LOCAL" cluster upgrade -f "$trial/cluster.json" --node lk2 --sequence "$1" \
        --release "$version" --reboot --timeout 90s
}
paused() {
    local phase=$1 pattern=$2 sequence=${3:-2}
    if upgrade "$sequence" >"$trial/$phase.out" 2>"$trial/$phase.log"; then
        echo "unexpected success during $phase" >&2; exit 1
    fi
    cat "$trial/$phase.log" >&2
    grep -Eq "$pattern" "$trial/$phase.log"
    k get node lk2 -o json | jq -e --arg uid "$uid" '.metadata.uid == $uid and .spec.unschedulable == true'
}
wait_for ready 1
original=$(k get pod -l app=reboot -o json | jq -er '.items[] | select(.spec.nodeName=="lk2") | .metadata.uid')
paused placement 'no spare placement'
k label node lk3 trial=worker
paused budget 'paused on eviction .*429'
grep -q 'would violate the pod.s disruption budget' "$trial/budget.log"
paused competing 'cannot begin this operation' 3
k get pod -l app=reboot -o json | jq -e --arg uid "$original" '
    (.items | length) == 1 and .items[0].metadata.uid == $uid and .items[0].metadata.deletionTimestamp == null'
k scale deployment reboot --replicas=2
wait_for ready 2
paused drained 'worker drained, have the host manager reboot'
paused resumed 'worker drained, have the host manager reboot'
cmp "$trial/drained.out" "$trial/resumed.out"
jq -e --arg uid "$uid" --arg boot "$boot" '
    .phase == "AwaitingReboot" and .nodeUid == $uid and .boot == $boot and .wasCordoned == false' "$trial/drained.out"
replacements() {
    ready 2 && k get pods -o json | jq -e --arg original "$original" '
        (.items | length) == 2 and all(.items[]; .metadata.uid != $original and .spec.nodeName == "lk3")' &&
        [[ $(k exec deployment/reboot -- wget -qO- http://127.0.0.1:8080) == OK ]]
}
wait_for replacements
verify
# A scheduled reboot allows SSH to acknowledge the request before shutdown.
worker "test \"\$(cat /proc/sys/kernel/random/boot_id)\" = '$boot' && sudo systemd-run --on-active=2s systemctl reboot"
rejoined() {
    local new
    new=$(worker 'cat /proc/sys/kernel/random/boot_id' 2>/dev/null) || return 1
    [[ -n $new && $new != "$boot" ]] || return 1
    k get node lk2 -o json | jq -e --arg boot "$new" --arg uid "$uid" '
        .metadata.uid == $uid and .spec.unschedulable == true and .status.nodeInfo.bootID == $boot and
        any(.status.conditions[]; .type == "Ready" and .status == "True")' >/dev/null
}
deadline=$((SECONDS + 150))
probes=0
until rejoined; do
    # Stop on the first failed application probe, including during the reboot.
    replacements
    probes=$((probes + 1))
    (( SECONDS < deadline )) || { echo "worker failed to rejoin" >&2; exit 1; }
    sleep 2
done
(( probes > 0 ))
echo "$probes successful checks while waiting for a new Ready boot"
verify
upgrade 2 >"$trial/complete.json"
jq -e '.phase == "Complete" and .sequence == 2' "$trial/complete.json"
upgrade 2 >"$trial/replay.json"
cmp "$trial/complete.json" "$trial/replay.json"
if upgrade 1 >"$trial/stale.out" 2>"$trial/stale.log"; then
    echo "stale sequence accepted after reboot" >&2; exit 1
fi
grep -q 'cannot begin this operation' "$trial/stale.log"
k get node lk2 -o json | jq -e --arg uid "$uid" '.metadata.uid == $uid and .spec.unschedulable != true'
replacements
echo 'worker reboot passed with a blocked drain, healthy replacements and idempotent resume'
