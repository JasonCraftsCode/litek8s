# shellcheck shell=bash
# Sourced by spec15-dedicated.sh after the isolated node and namespace are ready.
# shellcheck disable=SC2034,SC2154
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
    printf 'Run spec15-dedicated.sh with SPEC15_SHARED_ONLY=1 to start the isolated fixture.\n' >&2
    exit 2
fi

shared_class=microvm-shared
idle_seconds=30
ns_uid=$(k get namespace "$namespace" -o jsonpath='{.metadata.uid}')
[[ -n $ns_uid ]] || fail 'shared group namespace has no UID'
cat > "$work/shared-class.yaml" <<YAML
apiVersion: node.k8s.io/v1
kind: RuntimeClass
metadata:
  name: $shared_class
  annotations:
    litek8s.dev/microvm-shared-namespace-uid: "$ns_uid"
    litek8s.dev/microvm-shared-cpu: "350m"
    litek8s.dev/microvm-shared-memory: "96Mi"
    litek8s.dev/microvm-shared-idle-seconds: "$idle_seconds"
handler: microvm-shared
overhead: {podFixed: {cpu: 10m, memory: 4Mi}}
scheduling: {nodeSelector: {$label: "true"}}
YAML
k create -f "$work/shared-class.yaml"
class_uid=$(k get runtimeclass "$shared_class" -o jsonpath='{.metadata.uid}')

make_shared_deployment() {
    local app=$1
    cat <<YAML
apiVersion: apps/v1
kind: Deployment
metadata: {name: $app}
spec:
  replicas: 1
  selector: {matchLabels: {app: $app}}
  strategy: {type: RollingUpdate, rollingUpdate: {maxSurge: 1, maxUnavailable: 0}}
  template:
    metadata: {labels: {app: $app}}
    spec:
      runtimeClassName: $shared_class
      automountServiceAccountToken: false
      terminationGracePeriodSeconds: 2
      containers:
      - name: app
        image: $image
        imagePullPolicy: IfNotPresent
        env:
        - {name: REVISION, value: v1}
        command:
        - sh
        - -ec
        - |
          printf '$app:%s\n' "\$REVISION" > /tmp/index.html
          nc -l -p 18082 -e /bin/cat > /tmp/echo.log 2>&1 &
          exec httpd -f -p 8080 -h /tmp
        resources: {requests: {cpu: 60m, memory: 8Mi}, limits: {cpu: 150m, memory: 20Mi}}
        readinessProbe: {httpGet: {path: /, port: 8080}, initialDelaySeconds: 12, periodSeconds: 1}
---
apiVersion: v1
kind: Service
metadata: {name: $app}
spec:
  selector: {app: $app}
  ports: [{port: 8080, targetPort: 8080}]
YAML
}

ready_member() {
    p get pods -l "app=$1" -o json | jq -er '
        [.items[] | select(.metadata.deletionTimestamp == null and
            any(.status.conditions[]?; .type == "Ready" and .status == "True")) | .metadata.name]
        | select(length == 1) | .[0]'
}

member_record() {
    local uid=$1
    local records=("$node_dir"/microvm/*.json)
    [[ -f ${records[0]} ]] || return 1
    jq -ces --arg uid "$uid" '
        [.[] | select(.pod_uid == $uid and .phase == "Ready" and .shared != null)]
        | select(length == 1) | .[0]' "${records[@]}"
}

capture_shared() {
    local pod=$1 target=$2 object uid record id group_id group generation group_record pid start boot ip tap fd found=0
    object=$(p get pod "$pod" -o json) || return 1
    uid=$(jq -er '.metadata.uid' <<< "$object") || return 1
    ip=$(jq -er '.status.podIP' <<< "$object") || return 1
    record=$(member_record "$uid") || return 1
    id=$(jq -er '.id | select(test("^[0-9a-f]{32}$"))' <<< "$record") || return 1
    group_id=$(jq -er '.shared.group | select(test("^[0-9a-f]{32}$"))' <<< "$record") || return 1
    generation=$(jq -er '.shared.generation | select(test("^[0-9a-f]{32}$"))' <<< "$record") || return 1
    group_record=$(cat "$node_dir/microvm/groups/$group_id.json") || return 1
    jq -e --arg group "$group_id" --arg generation "$generation" --arg class "$class_uid" --arg ns "$ns_uid" '
        .id == $group and .generation == $generation and .phase == "Ready"
        and .config.class_uid == $class and .config.namespace_uid == $ns' <<< "$group_record" >/dev/null || return 1
    boot=$(p exec "$pod" -c app -- cat /proc/sys/kernel/random/boot_id) || return 1
    [[ -n $boot && $boot != "$host_boot" && $boot == "$(jq -er .boot_id <<< "$record")" \
        && $boot == "$(jq -er .boot_id <<< "$group_record")" ]] || return 1
    jq -e --arg id "$id" 'any(.status.containerStatuses[]?; .name == "app" and
        (.containerID // "" | startswith("microvm://vm-" + $id + ".")))' <<< "$object" >/dev/null || return 1
    [[ $ip == "$(jq -er .address <<< "$record")" && $(cat "$node_dir/crun/ipam/$ip") == "microvm-$id" ]] || return 1
    group=/sys/fs/cgroup/litek8s/microvms/$generation
    read -r pid < "$group/cgroup.procs" || return 1
    [[ $pid =~ ^[1-9][0-9]*$ && $(wc -l < "$group/cgroup.procs") -eq 1 ]] || return 1
    cmp -s "/proc/$pid/exe" "$helper" || return 1
    start=$(python3 - "$pid" <<'PY'
import pathlib
import sys
print(pathlib.Path(f"/proc/{sys.argv[1]}/stat").read_text().rsplit(") ", 1)[1].split()[19])
PY
    ) || return 1
    for fd in /proc/"$pid"/fd/*; do
        case $(readlink "$fd" 2>/dev/null || true) in
            'anon_inode:kvm-vm'|'anon_inode:[kvm-vm]') found=1; break ;;
        esac
    done
    (( found == 1 )) || return 1
    tap=lkv${generation:0:12}
    [[ $(cat "/sys/class/net/$tap/ifalias") == "litek8s-microvm:$generation" \
        && $(cat "/sys/class/net/$tap/brport/hairpin_mode") == 1 \
        && $(cat "/sys/class/net/$tap/brport/learning") == 1 \
        && $(cat "$group/memory.max") == "$(jq -er .budget.host_memory_bytes <<< "$group_record")" ]] || return 1
    jq -n --arg pod "$pod" --arg uid "$uid" --arg id "$id" --arg group "$group_id" --arg generation "$generation" \
        --arg boot "$boot" --arg pid "$pid" --arg start "$start" --arg ip "$ip" --arg tap "$tap" \
        '{pod:$pod,uid:$uid,id:$id,group:$group,generation:$generation,boot:$boot,pid:$pid,start:$start,ip:$ip,tap:$tap}' > "$target"
    printf '%s\n' "$record" > "$target.journal"
    printf '%s\n' "$group_record" > "$target.group"
    printf '%s\n' "$object" > "$target.pod"
}

same_guest() {
    jq -es '.[0] as $a | .[1] as $b | $a.group == $b.group and $a.generation == $b.generation
        and $a.boot == $b.boot and $a.pid == $b.pid and $a.start == $b.start and $a.tap == $b.tap' "$1" "$2" >/dev/null
}

separate_members() {
    same_guest "$1" "$2" && jq -es '.[0] as $a | .[1] as $b | $a.uid != $b.uid and $a.id != $b.id and $a.ip != $b.ip' "$1" "$2" >/dev/null
}

wait_shared() {
    local app=$1 target=$2 deadline pod
    deadline=$((SECONDS + 150))
    until pod=$(ready_member "$app") && capture_shared "$pod" "$target"; do
        (( SECONDS < deadline )) || fail "$app did not become Ready in an owned KVM guest"
        sleep 1
    done
}

wait_pod_gone() {
    local pod=$1 deadline selected
    deadline=$((SECONDS + 90))
    until selected=$(p get pod "$pod" --ignore-not-found -o name) && [[ -z $selected ]]; do
        (( SECONDS < deadline )) || fail "Pod $pod did not finish deletion"
        sleep 0.2
    done
}

shared_service_ip() { p get service "$1" -o jsonpath='{.spec.clusterIP}'; }
shared_get() { p exec "$1" -c app -- wget -T 3 -qO- "http://$2:8080/"; }
shared_stream() {
    exec kubectl --kubeconfig "$KUBECONFIG" --context "$context" --namespace "$namespace" --request-timeout=0 "$@"
}

verify_workload_pool() {
    local generation
    generation=$(jq -er .generation "$1")
    # The guest logs kernel readback after setting the parent of all member
    # cgroups. Its workload pool excludes supervisor and VM headroom.
    grep -F 'microvm-guest: shared workload limits cpu.max=35000 100000 memory.max=100663296' \
        "/run/litek8s/microvm/$generation/vmm.log" > "$1.workload-pool" \
        || fail "missing effective guest cgroup limits for $generation"
}

host_boot=$(< /proc/sys/kernel/random/boot_id)
for app in shared-a shared-b; do
    make_shared_deployment "$app" > "$work/$app.yaml"
    p create -f "$work/$app.yaml"
done
wait_shared shared-a "$work/a.initial.json"
wait_shared shared-b "$work/b.initial.json"
separate_members "$work/a.initial.json" "$work/b.initial.json" || fail 'Deployments lack two sandbox identities in one KVM guest'
verify_workload_pool "$work/a.initial.json"
a_pod=$(jq -er .pod "$work/a.initial.json")
b_pod=$(jq -er .pod "$work/b.initial.json")
a_service=$(shared_service_ip shared-a)
b_service=$(shared_service_ip shared-b)
[[ $(shared_get "$a_pod" "$(jq -er .ip "$work/b.initial.json")") == shared-b:v1 \
    && $(shared_get "$b_pod" "$a_service") == shared-a:v1 \
    && $(shared_get "$b_pod" "$b_service") == shared-b:v1 ]] || fail 'initial shared Pod and Service traffic failed'
check shared-kvm-distinct-sandboxes-and-services

# shellcheck disable=SC2016 # Expand the variables in the guest shell.
shared_stream exec "$b_pod" -c app -- sh -c '
    while true; do
        a=$(wget -T 2 -qO- "http://$1:8080/") || { echo "FAIL shared-a"; exit 1; }
        b=$(wget -T 2 -qO- "http://$2:8080/") || { echo "FAIL shared-b"; exit 1; }
        case "$a $b" in
            "shared-a:v1 shared-b:v1"|"shared-a:v2 shared-b:v1") echo "OK $a $b" ;;
            *) echo "FAIL unexpected response: $a $b"; exit 1 ;;
        esac
        sleep 0.2
    done' sh "$a_service" "$b_service" > "$work/rollout-traffic.log" 2> "$work/rollout-traffic-stderr.log" &
traffic_pid=$!
wait_traffic() {
    local before=$1 deadline
    deadline=$((SECONDS + 20))
    until (( $(grep -c '^OK ' "$work/rollout-traffic.log" || true) > before )); do
        kill -0 "$traffic_pid" || fail 'continuous rollout traffic stopped'
        (( SECONDS < deadline )) || fail 'continuous rollout traffic stalled'
        sleep 0.2
    done
    kill -0 "$traffic_pid" || fail 'continuous rollout traffic stopped'
    if grep -q '^FAIL ' "$work/rollout-traffic.log"; then fail 'traffic was interrupted during rollout'; fi
}
wait_traffic 2

observe_surge() {
    local old_pod=$1 revision=$2 phase=$3 deadline object new_pod old_uid new_uid
    deadline=$((SECONDS + 120))
    while (( SECONDS < deadline )); do
        object=$(p get pods -l app=shared-a -o json) || { sleep 0.2; continue; }
        if old_uid=$(jq -er --arg old "$old_pod" '.items[] | select(.metadata.name == $old and
            .metadata.deletionTimestamp == null and any(.status.conditions[]?; .type == "Ready" and .status == "True"))
            | .metadata.uid' <<< "$object")             && new_pod=$(jq -er --arg old "$old_pod" --arg revision "$revision" '.items[] |
                select(.metadata.name != $old and .metadata.deletionTimestamp == null
                    and any(.spec.containers[].env[]?; .name == "REVISION" and .value == $revision)
                    and any(.status.containerStatuses[]?; .state.running != null)) | .metadata.name' <<< "$object"); then
            new_uid=$(jq -er --arg pod "$new_pod" '.items[] | select(.metadata.name == $pod) | .metadata.uid' <<< "$object")
            if member_record "$old_uid" > "$work/$phase-old-member.json" \
                && member_record "$new_uid" > "$work/$phase-new-member.json"; then
                jq -es '.[0] as $old | .[1] as $new | $old.id != $new.id and $old.address != $new.address
                    and $old.shared.group == $new.shared.group and $old.shared.generation == $new.shared.generation
                    and $old.boot_id == $new.boot_id' "$work/$phase-old-member.json" "$work/$phase-new-member.json" >/dev/null \
                    || fail "$phase surge spanned multiple guests or reused a sandbox"
                printf '%s\n' "$object" > "$work/$phase-surge-pods.json"
                return 0
            fi
        fi
        kill -0 "$traffic_pid" || fail "traffic failed during $phase surge"
        sleep 0.2
    done
    fail "$phase did not show a Running surge Pod beside the old Ready Pod"
}

for revision in v2 v1; do
    previous_pod=$a_pod
    samples=$(grep -c '^OK ' "$work/rollout-traffic.log")
    if [[ $revision == v2 ]]; then
        phase=forward
        p set env deployment/shared-a REVISION=v2
    else
        phase=rollback
        p rollout undo deployment/shared-a
    fi
    observe_surge "$previous_pod" "$revision" "$phase"
    p rollout status deployment/shared-a --request-timeout=155s --timeout=150s
    wait_pod_gone "$previous_pod"
    wait_shared shared-a "$work/a.$phase.json"
    a_pod=$(jq -er .pod "$work/a.$phase.json")
    same_guest "$work/a.initial.json" "$work/a.$phase.json" || fail "$phase replaced the shared guest"
    separate_members "$work/a.$phase.json" "$work/b.initial.json" || fail "$phase affected the other sandbox"
    if ! capture_shared "$b_pod" "$work/b.$phase.json" || ! cmp -s "$work/b.initial.json" "$work/b.$phase.json"; then
        fail "$phase replaced the other workload's sandbox"
    fi
    [[ $(shared_get "$b_pod" "$a_service") == shared-a:"$revision" ]] || fail "$phase Service did not reach the intended revision"
    wait_traffic "$samples"
done
stop_job "$traffic_pid"
traffic_pid=''
if grep -q '^FAIL ' "$work/rollout-traffic.log"; then fail 'traffic was interrupted during rollout'; fi
check shared-surge-roll-forward-and-back-with-continuous-traffic

a_ip=$(jq -er .ip "$work/a.rollback.json")
cat > "$work/shared-policy-allow.yaml" <<'YAML'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: shared-a-ingress}
spec:
  podSelector: {matchLabels: {app: shared-a}}
  policyTypes: [Ingress]
  ingress:
  - from: [{podSelector: {matchLabels: {app: shared-b}}}]
YAML
cat > "$work/shared-policy-deny.yaml" <<'YAML'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: shared-a-ingress}
spec:
  podSelector: {matchLabels: {app: shared-a}}
  policyTypes: [Ingress]
  ingress: []
YAML
p apply -f "$work/shared-policy-allow.yaml"
[[ $(shared_get "$b_pod" "$a_ip") == shared-a:v1 && $(shared_get "$b_pod" "$a_service") == shared-a:v1 ]] \
    || fail 'same-guest NetworkPolicy did not permit shared-b'

mkfifo "$work/warm-input"
exec {warm_fd}<>"$work/warm-input"
shared_stream exec -i "$b_pod" -c app -- nc "$a_ip" 18082 < "$work/warm-input" > "$work/warm-output.log" 2> "$work/warm-stderr.log" &
warm_pid=$!
expect_warm_echo() {
    local marker=$1 deadline
    printf '%s\n' "$marker" >&"$warm_fd"
    deadline=$((SECONDS + 20))
    until grep -Fxq "$marker" "$work/warm-output.log"; do
        kill -0 "$warm_pid" || fail 'shared Pod TCP flow closed'
        (( SECONDS < deadline )) || fail "the warm TCP connection did not echo $marker"
        sleep 0.2
    done
}
expect_warm_echo before-deny
p apply -f "$work/shared-policy-deny.yaml"
new_flow() {
    # A transport failure in kubectl exec cannot look like the remote blocked sentinel.
    # shellcheck disable=SC2016
    p exec "$b_pod" -c app -- sh -c '
        if wget -T 2 -qO /dev/null "http://$1:8080/"; then echo allowed; else echo blocked; fi' sh "$1"
}
deadline=$((SECONDS + 45))
until [[ $(new_flow "$a_ip") == blocked && $(new_flow "$a_service") == blocked ]]; do
    kill -0 "$warm_pid" || fail 'warm TCP connection closed before verifying deny rules'
    (( SECONDS < deadline )) || fail 'same-guest NetworkPolicy did not deny new direct and Service connections'
    sleep 0.2
done
expect_warm_echo after-deny
[[ $(shared_get "$b_pod" "$b_service") == shared-b:v1 ]] || fail 'policy denied traffic to the unrelated Service'
iptables-save > "$work/shared-policy-while-denied.iptables"
stop_job "$warm_pid"
warm_pid=''
exec {warm_fd}>&-
p apply -f "$work/shared-policy-allow.yaml"
deadline=$((SECONDS + 45))
until [[ $(shared_get "$b_pod" "$a_ip") == shared-a:v1 && $(shared_get "$b_pod" "$a_service") == shared-a:v1 ]]; do
    (( SECONDS < deadline )) || fail 'same-guest NetworkPolicy did not restore access'
    sleep 0.2
done
check shared-networkpolicy-permits-denies-and-keeps-warm-flow

cat > "$work/shared-capacity.yaml" <<YAML
apiVersion: v1
kind: Pod
metadata: {name: capacity-probe}
spec:
  runtimeClassName: $shared_class
  nodeName: $node
  automountServiceAccountToken: false
  containers:
  - name: app
    image: $image
    command: [sleep, "120"]
    resources: {requests: {cpu: 275m, memory: 8Mi}, limits: {cpu: 275m, memory: 12Mi}}
YAML
if p create -f "$work/shared-capacity.yaml" > "$work/shared-capacity-create.log" 2>&1; then
    deadline=$((SECONDS + 90))
    until p get events -o json > "$work/shared-capacity-events.json" && jq -e '
        any(.items[]; .involvedObject.name == "capacity-probe" and .reason == "FailedCreatePodSandBox"
            and (.message | contains("shared microVM group capacity exhausted")))' "$work/shared-capacity-events.json" >/dev/null; do
        (( SECONDS < deadline )) || fail 'full group did not report a sandbox capacity error for the directly bound Pod'
        sleep 1
    done
    p get pod capacity-probe -o json > "$work/shared-capacity-pod.json"
    jq -e '.status.phase == "Pending" and all(.status.containerStatuses[]?; (.containerID // "") == "")' \
        "$work/shared-capacity-pod.json" >/dev/null || fail 'the full group started the directly bound Pod'
    p delete pod capacity-probe --request-timeout=95s --timeout=90s
else
    grep -Fq 'shared microVM group capacity' "$work/shared-capacity-create.log" \
        || fail 'capacity probe was rejected for an unrelated reason'
fi
check shared-group-capacity-rejects-direct-binding

denied_namespace=$namespace-outside
k create namespace "$denied_namespace"
if k --namespace "$denied_namespace" create -f "$work/shared-capacity.yaml" > "$work/shared-denied-admission.log" 2>&1; then
    fail 'an ungranted Namespace joined the shared group'
fi
grep -Fq 'does not grant access to this Namespace UID' "$work/shared-denied-admission.log" \
    || fail 'the ungranted Pod was rejected for an unrelated reason'
k delete namespace "$denied_namespace" --request-timeout=95s --timeout=90s
denied_namespace=''
check shared-group-grant-restricts-namespace-uid

capture_shared "$a_pod" "$work/a.before-loss.json" || fail 'could not validate the VMM before testing loss'
separate_members "$work/a.before-loss.json" "$work/b.initial.json" || fail 'workloads no longer share the original guest'
python3 - "$helper" "$work/a.before-loss.json" <<'PY'
import json
import os
import pathlib
import signal
import sys

helper = pathlib.Path(sys.argv[1])
record = json.loads(pathlib.Path(sys.argv[2]).read_text())
pid = int(record["pid"])
process = pathlib.Path(f"/proc/{pid}")
fd = os.pidfd_open(pid)
try:
    start = (process / "stat").read_text().rsplit(") ", 1)[1].split()[19]
    if start != record["start"] or not (process / "exe").samefile(helper):
        raise SystemExit("refusing to signal a process without verified fixture ownership")
    cgroup = pathlib.Path("/sys/fs/cgroup/litek8s/microvms", record["generation"], "cgroup.procs")
    if cgroup.read_text().split() != [str(pid)]:
        raise SystemExit("refusing to signal a process outside its fixture cgroup")
    signal.pidfd_send_signal(fd, signal.SIGKILL)
finally:
    os.close(fd)
PY

wait_replacement() {
    local app=$1 previous=$2 target=$3 deadline pod
    deadline=$((SECONDS + 150))
    until pod=$(ready_member "$app") && capture_shared "$pod" "$target" && jq -es '
        .[0] as $old | .[1] as $new | $old.group == $new.group and $old.id != $new.id
        and $old.generation != $new.generation and $old.boot != $new.boot' "$previous" "$target" >/dev/null; do
        (( SECONDS < deadline )) || fail "$app did not recover in a new KVM guest after VM loss"
        sleep 1
    done
}
wait_replacement shared-a "$work/a.before-loss.json" "$work/a.replaced.json"
wait_replacement shared-b "$work/b.initial.json" "$work/b.replaced.json"
separate_members "$work/a.replaced.json" "$work/b.replaced.json" || fail 'VM loss did not reunite both workloads in the configured group'
verify_workload_pool "$work/a.replaced.json"
a_pod=$(jq -er .pod "$work/a.replaced.json")
b_pod=$(jq -er .pod "$work/b.replaced.json")
[[ $(shared_get "$b_pod" "$a_service") == shared-a:v1 && $(shared_get "$b_pod" "$b_service") == shared-b:v1 ]] \
    || fail 'replacement guest did not recover Service traffic'
check shared-vm-loss-replaces-kvm-and-recovers-workloads

wait_member_teardown() {
    local member=$1 id ip tap mac deadline
    id=$(jq -er .id "$member")
    ip=$(jq -er .ip "$member")
    tap=$(jq -er .tap "$member")
    mac=$(python3 - "$ip" <<'PY'
import ipaddress
import sys
print("02:4c:" + ":".join(f"{b:02x}" for b in ipaddress.IPv4Address(sys.argv[1]).packed))
PY
    )
    deadline=$((SECONDS + 30))
    until [[ ! -e $node_dir/microvm/$id.json && ! -e $node_dir/microvm/scratch/$id && ! -e $node_dir/crun/ipam/$ip ]]; do
        (( SECONDS < deadline )) || fail "sandbox $id retained its record or IP lease"
        sleep 0.2
    done
    if [[ -e /sys/class/net/$tap ]]; then
        bridge -j fdb show dev "$tap" > "$member.fdb-after-removal.json"
        jq -e --arg mac "$mac" 'all(.[]; .mac != $mac)' "$member.fdb-after-removal.json" >/dev/null \
            || fail "sandbox $id retained a bridge forwarding entry"
    fi
}

p delete deployment shared-a --cascade=foreground --request-timeout=100s --timeout=95s
wait_pod_gone "$a_pod"
wait_member_teardown "$work/a.replaced.json"
if ! capture_shared "$b_pod" "$work/b.after-a-delete.json" || ! cmp -s "$work/b.replaced.json" "$work/b.after-a-delete.json"; then
    fail 'tearing down shared-a disturbed shared-b'
fi
[[ $(shared_get "$b_pod" "$b_service") == shared-b:v1 ]] || fail 'shared-b lost Service traffic after member deletion'
check shared-member-teardown-releases-only-its-resources

group_id=$(jq -er .group "$work/b.replaced.json")
generation=$(jq -er .generation "$work/b.replaced.json")
group_file=$node_dir/microvm/groups/$group_id.json
scale_down_shared_b() {
    p scale deployment/shared-b --replicas=0
    wait_pod_gone "$b_pod"
    wait_member_teardown "$1"
}
record_idle() {
    local target=$1 deadline
    deadline=$((SECONDS + 15))
    until jq -e --arg generation "$generation" '.generation == $generation and .phase == "Ready"
        and (.idle_since | type == "number")' "$group_file" > "$target" 2> "$work/shared-idle-read.log"; do
        (( SECONDS < deadline )) || fail 'empty group did not keep its guest with an idle timestamp'
        sleep 0.2
    done
    cp "$group_file" "$target"
}

scale_down_shared_b "$work/b.replaced.json"
record_idle "$work/group.idle.json"
sleep 3
[[ -d /run/litek8s/microvm/$generation ]] || fail 'empty group discarded its warm guest early'
p scale deployment/shared-b --replicas=1
wait_shared shared-b "$work/b.reused.json"
b_pod=$(jq -er .pod "$work/b.reused.json")
same_guest "$work/b.replaced.json" "$work/b.reused.json" || fail 'scale-up did not reuse the retained warm guest'
jq -es '.[0] as $old | .[1] as $new | $old.uid != $new.uid and $old.id != $new.id' \
    "$work/b.replaced.json" "$work/b.reused.json" >/dev/null || fail 'scale-up reused the removed sandbox identity'
[[ $(shared_get "$b_pod" "$b_service") == shared-b:v1 ]] || fail 'warm guest reuse did not restore Service traffic'
scale_down_shared_b "$work/b.reused.json"
record_idle "$work/group.final-idle.json"
idle_since=$(jq -er .idle_since "$work/group.final-idle.json")
tap=$(jq -er .tap "$work/b.reused.json")
deadline=$((SECONDS + idle_seconds + 45))
while [[ -e $group_file || -e /run/litek8s/microvm/$generation \
    || -e /sys/fs/cgroup/litek8s/microvms/$generation || -e /sys/class/net/$tap ]]; do
    (( SECONDS < deadline )) || fail 'idle group left a journal, run directory, cgroup or TAP after expiry'
    sleep 1
done
(( $(date +%s) >= idle_since + idle_seconds )) || fail 'empty group reaped the VMM before its idle deadline'
check shared-warm-retention-reuse-and-idle-reaping

k delete namespace "$namespace" --request-timeout=125s --timeout=120s
namespace_created=0
shared_expected=(real-kvm bundled-agent-enrollment shared-kvm-distinct-sandboxes-and-services
    shared-surge-roll-forward-and-back-with-continuous-traffic shared-networkpolicy-permits-denies-and-keeps-warm-flow
    shared-group-capacity-rejects-direct-binding shared-group-grant-restricts-namespace-uid
    shared-vm-loss-replaces-kvm-and-recovers-workloads shared-member-teardown-releases-only-its-resources
    shared-warm-retention-reuse-and-idle-reaping)
printf '%s\n' "${shared_expected[@]}" > "$work/expected-checks.txt"
cmp -s "$work/expected-checks.txt" "$work/checks.txt" || fail 'one or more required shared fixture checks did not run'
printf 'All %s shared microVM fixture checks passed. Evidence at %s\n' "${#shared_expected[@]}" "$work"
