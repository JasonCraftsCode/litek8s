# shellcheck shell=bash disable=SC2154
# Sourced by etcd-integration-e2e.sh with a disposable etcd 3.6.5.
stable="127.0.0.1:$api_port"
conversion_prefix="$prefix/conversion"
conversion=(--etcd-endpoints "$endpoint" --etcd-prefix "$conversion_prefix"
    --etcd-ca-file "$WORK/ca.crt" --etcd-cert-file "$WORK/litek8s.crt" --etcd-key-file "$WORK/litek8s.key")
start_api "$WORK/conversion" --storage-backend=etcd "${conversion[@]}" --enable-csi
kubectl create -f - >/dev/null <<'JSON'
{"apiVersion":"v1","kind":"PersistentVolumeClaim","metadata":{"name":"protected","annotations":{"volume.kubernetes.io/storage-provisioner":"conversion.spec12.test"},"finalizers":["kubernetes.io/pvc-protection"]},"spec":{"storageClassName":"","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}}
JSON
stop_api
reject_server "$WORK/conversion-reject.log" 'cluster still has CSI claims or finalizers' \
    "${conversion[@]}" --data-dir "$WORK/conversion" --etcd-api-endpoint "$stable"
ctl get "$conversion_prefix/v1/identity" -w json | jq -e '.count == null or .count == 0' >/dev/null
start_api "$WORK/conversion" --storage-backend=etcd "${conversion[@]}" --enable-csi
kubectl create configmap conversion-retry >/dev/null
stop_api
start_api "$WORK/conversion" --storage-backend=etcd "${conversion[@]}" --enable-csi --etcd-api-endpoint "$stable"
kubectl get pvc protected >/dev/null
kubectl get configmap conversion-retry >/dev/null
ctl get "$conversion_prefix/v1/identity" -w json | jq -e '.count == 1' >/dev/null
stop_api
echo 'failed multi-server conversion left the single-frontend prefix writable and allowed a corrected conversion'

multi_prefix="$prefix/multi"
args=(--storage-backend=etcd --etcd-endpoints "$endpoint" --etcd-prefix "$multi_prefix"
    --etcd-ca-file "$WORK/ca.crt" --etcd-cert-file "$WORK/litek8s.crt" --etcd-key-file "$WORK/litek8s.key")
frontend() {
    local index=$1 port=$2
    shift 2
    exec "$LK" apiserver --no-node --no-cluster-dns --in-cluster-port=0 --no-observability \
        --listen "127.0.0.1:$port" --authorization-mode=RBAC \
        --data-dir "$WORK/multi-$index" --kubeconfig "$WORK/kube-$index" "${args[@]}" "$@" \
        >"$WORK/multi-$index.log" 2>&1
}
k() {
    local index=$1
    shift
    kubectl --kubeconfig "$WORK/kube-$index" --request-timeout=8s "$@"
}
writer_index() {
    local address
    address=$(ctl get "$multi_prefix/v1/writer" --print-value-only | jq -r '.address')
    case "$address" in
        "127.0.0.1:$api_port") echo 1 ;;
        "127.0.0.1:$other_port") echo 2 ;;
        *) return 1 ;;
    esac
}
wait_writer() {
    local want=$1
    for _ in $(seq 1 150); do
        if [[ $(writer_index) == "$want" ]] && k "$want" get --raw /readyz >/dev/null 2>&1; then return; fi
        sleep 0.2
    done
    return 1
}
frontend 1 "$api_port" --etcd-api-endpoint "$stable" &
multi_pids[1]=$!
frontend 2 "$other_port" --etcd-api-endpoint "$stable" &
multi_pids[2]=$!
for i in 1 2; do
    for _ in $(seq 1 120); do
        if [[ -f "$WORK/kube-$i" ]] && k "$i" get endpoints kubernetes >/dev/null 2>&1; then break; fi
        kill -0 "${multi_pids[$i]}"
        sleep 0.2
    done
    k "$i" get endpoints kubernetes -o json | jq -e --arg target "$stable" '.subsets[0] | (.addresses[0].ip + ":" + (.ports[0].port | tostring)) == $target'
done
writer=$(writer_index)
standby=$((3 - writer))
wait_writer "$writer"
k "$standby" get --raw /readyz >/dev/null
if k "$writer" get --raw /litek8s/v1/etcd-writer-ready >"$WORK/untrusted-writer-probe.log" 2>&1; then
    echo 'an ordinary API credential passed the internal writer probe' >&2
    exit 1
fi
grep -F 'writer probe rejected' "$WORK/untrusted-writer-probe.log"
if ! cmp -s "$WORK/multi-1/join-token" "$WORK/multi-2/join-token"; then exit 1; fi
if ! cmp -s "$WORK/multi-1/sa.key" "$WORK/multi-2/sa.key"; then exit 1; fi
k "$standby" get --raw /cacerts >"$WORK/shared-ca"
k "$writer" get --raw /cacerts | cmp -s "$WORK/shared-ca" -
k "$writer" get --raw /openid/v1/jwks >"$WORK/shared-jwks"
k "$standby" get --raw /openid/v1/jwks | cmp -s "$WORK/shared-jwks" -
k "$standby" create serviceaccount survivor
sa_token=$(k "$standby" create token survivor --duration=10m)
[[ $(grep -hc 'starting controllers' "$WORK/multi-$writer.log") == 1 ]]
[[ $(grep -hc 'starting controllers' "$WORK/multi-$standby.log") == 0 ]]

k "$writer" create -f - >/dev/null <<'JSON'
{"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","metadata":{"name":"checks.fixture.test"},"spec":{"group":"fixture.test","scope":"Namespaced","names":{"plural":"checks","singular":"check","kind":"Check"},"versions":[{"name":"v1","served":true,"storage":true,"schema":{"openAPIV3Schema":{"type":"object"}}}]}}
JSON
k "$standby" get --raw /apis/fixture.test/v1 | jq -e '.resources | any(.name == "checks")'
k "$standby" create -f - >/dev/null <<'JSON'
{"apiVersion":"fixture.test/v1","kind":"Check","metadata":{"name":"via-standby"}}
JSON
k "$writer" get --raw /apis/fixture.test/v1/namespaces/default/checks/via-standby >/dev/null

# Both frontends submit allocations; each result must come from fresh state on
# the same writer. An explicit request for the same allocation can only win once.
service() {
    local i=$1 name=$2 requested=${3:-0} protocol=${4:-TCP}
    k "$i" create -f - >/dev/null <<JSON
{"apiVersion":"v1","kind":"Service","metadata":{"name":"$name","labels":{"suite":"etcd-multi"}},"spec":{"type":"NodePort","ports":[{"port":80,"nodePort":$requested,"protocol":"$protocol"}]}}
JSON
}
jobs=()
for n in $(seq 1 8); do
    service "$((1+n%2))" "multi-auto-$n" &
    jobs+=("$!")
done
for job in "${jobs[@]}"; do wait "$job"; done
service 1 multi-explicit-1 32001 >"$WORK/explicit-1" 2>&1 &
first=$!
service 2 multi-explicit-2 32001 UDP >"$WORK/explicit-2" 2>&1 &
second=$!
wins=0
if wait "$first"; then wins=$((wins+1)); fi
if wait "$second"; then wins=$((wins+1)); fi
[[ "$wins" == 1 ]]
k "$standby" get svc -l suite=etcd-multi -o json | jq -e '
  (.items | length) == 9 and
  ([.items[].spec.clusterIP] | unique | length) == 9 and
  ([.items[].spec.ports[0].nodePort] | unique | length) == 9'
start_rv=$(k "$writer" get --raw '/api/v1/namespaces/default/configmaps?labelSelector=suite%3Detcd-multi' | jq -r '.metadata.resourceVersion')
page=$(k "$writer" get --raw '/api/v1/namespaces/default/services?labelSelector=suite%3Detcd-multi&limit=1')
continue_token=$(jq -r '.metadata.continue | @uri' <<<"$page")
k "$standby" get --raw "/api/v1/namespaces/default/services?labelSelector=suite%3Detcd-multi&limit=1&continue=$continue_token" \
    | jq -e --arg rv "$(jq -r '.metadata.resourceVersion' <<<"$page")" '.metadata.resourceVersion == $rv and (.items | length) == 1'
k "$standby" create -f - >/dev/null <<'JSON'
{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"before-failover","labels":{"suite":"etcd-multi"}}}
JSON
k "$writer" get cm before-failover >/dev/null

node_join() {
    local port=$1 node=$2 token
    token=$(<"$WORK/multi-1/agent-token")
    curl -fsS --max-time 8 --cacert "$WORK/shared-ca" -H "Authorization: Bearer $token" \
        -H 'X-Litek8s-Node-Password: disposable-fixture-password' -H 'Content-Type: application/json' \
        -d "{\"node\":\"$node\",\"podCidr\":\"10.42.8.0/24\"}" \
        "https://127.0.0.1:$port/apis/agent.litek8s.dev/v1/join" | jq -r '.podCidr'
}
node_join "$api_port" multi-node-1 >"$WORK/node-1" &
first=$!
node_join "$other_port" multi-node-2 >"$WORK/node-2" &
second=$!
wait "$first"
wait "$second"
[[ $(sort -u "$WORK/node-1" "$WORK/node-2" | wc -l | tr -d ' ') == 2 ]]
k "$standby" get nodes multi-node-1 multi-node-2 >/dev/null

node_session() {
    local port=$1
    python3 - "$WORK" "$port" "$stable" <<'PYTHON'
import json
import socket
import ssl
import struct
import sys
from pathlib import Path

work, port, stable = Path(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
token = (work / "multi-1/agent-token").read_text().strip()
context = ssl.create_default_context(cafile=str(work / "shared-ca"))
with socket.create_connection(("127.0.0.1", port), 8) as tcp:
    with context.wrap_socket(tcp, server_hostname="kubernetes.default.svc") as conn:
        conn.sendall((
            f"GET /apis/agent.litek8s.dev/v1/connect?node=multi-node-1 HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{port}\r\nConnection: Upgrade\r\nUpgrade: litek8s-agent/v1\r\n"
            f"Authorization: Bearer {token}\r\n"
            "X-Litek8s-Node-Password: disposable-fixture-password\r\n\r\n"
        ).encode())
        stream = conn.makefile("rb")
        assert stream.readline().split()[1] == b"101"
        for line in stream:
            if line == b"\r\n":
                break
        else:
            raise AssertionError("agent upgrade response ended early")

        def send(value):
            payload = json.dumps(value).encode()
            conn.sendall(struct.pack(">IBI", len(payload) + 5, 0, 0) + payload)

        def receive():
            length, kind, stream_id = struct.unpack(">IBI", stream.read(9))
            assert kind == 0 and stream_id == 0
            return json.loads(stream.read(length - 5))

        send({"type": "hello", "node": {"metadata": {"name": "multi-node-1"}}})
        welcome = receive()
        assert welcome["type"] == "welcome"
        assert f'{welcome["api_host"]}:{welcome["api_port"]}' == stable
        send({"type": "heartbeat"})
        for _ in range(20):
            if receive()["type"] == "heartbeat_ack":
                break
        else:
            raise AssertionError("agent heartbeat was not acknowledged")
PYTHON
}
port_for() {
    if [[ "$1" == 1 ]]; then echo "$api_port"; else echo "$other_port"; fi
}
node_session "$(port_for "$standby")"
k "$standby" -n kube-node-lease get lease multi-node-1 >/dev/null

# Keep a terminating Event across a writer change. The alternate API's
# finalizer removal must delete both storage rows in the successor's term.
event_core=/api/v1/namespaces/default/events
event_v1=/apis/events.k8s.io/v1/namespaces/default/events
event_name=multi-writer-event
event_uid=$(k "$standby" create --raw "$event_v1" -f - <<'JSON' | jq -er 'select(.apiVersion == "events.k8s.io/v1") | .metadata.uid'
{"apiVersion":"events.k8s.io/v1","kind":"Event","metadata":{"name":"multi-writer-event","finalizers":["fixture.test/hold"]},"regarding":{"apiVersion":"v1","kind":"ConfigMap","name":"before-failover","namespace":"default"},"reason":"Fixture","type":"Normal","action":"Test","reportingController":"fixture.test/controller","reportingInstance":"fixture"}
JSON
)
k "$standby" delete --raw "$event_core/$event_name" |
    jq -e --arg uid "$event_uid" '.metadata.uid == $uid and .metadata.deletionTimestamp != null'
event_rv=$(k "$writer" get --raw "$event_v1/$event_name" | jq -er '.metadata.resourceVersion')
k "$standby" get --raw "$event_core/$event_name" |
    jq -e --arg uid "$event_uid" --arg rv "$event_rv" '.metadata.uid == $uid and .metadata.resourceVersion == $rv'

# Pause after admission starts under the old term. It may not mutate the
# prefix after etcd has chosen a successor, even after resuming the process.
ca_bundle=$(openssl base64 -A -in "$WORK/ca.crt")
k "$standby" create -f - >/dev/null <<JSON
{"apiVersion":"admissionregistration.k8s.io/v1","kind":"ValidatingWebhookConfiguration","metadata":{"name":"paused-writer"},"webhooks":[{"name":"old-writer.fixture.test","admissionReviewVersions":["v1"],"sideEffects":"None","timeoutSeconds":20,"failurePolicy":"Fail","clientConfig":{"url":"https://127.0.0.1:$webhook_port/pause-writer","caBundle":"$ca_bundle"},"objectSelector":{"matchLabels":{"pause-writer":"yes"}},"rules":[{"operations":["CREATE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["configmaps"]}]}]}
JSON
k "$writer" create -f - >"$WORK/stale-write" 2>&1 <<'JSON' &
{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"stale-write","labels":{"pause-writer":"yes"}}}
JSON
pending_delete_pid=$!
for _ in $(seq 1 80); do [[ ! -e "$WORK/writer-paused" ]] || break; sleep 0.05; done
[[ -e "$WORK/writer-paused" ]]
kill -STOP "${multi_pids[$writer]}"
lease=$(ctl get "$multi_prefix/v1/writer" -w json | python3 -c 'import json, sys; print(format(json.load(sys.stdin)["kvs"][0]["lease"], "x"))')
ctl lease revoke "$lease"
wait_writer "$standby"
kill -CONT "${multi_pids[$writer]}"
touch "$WORK/release-writer"
if wait "$pending_delete_pid"; then exit 1; fi
pending_delete_pid=
grep -E 'writer term|writer lease' "$WORK/stale-write"
[[ -z $(k "$standby" get cm stale-write --ignore-not-found -o name) ]]
k "$standby" delete validatingwebhookconfiguration paused-writer >/dev/null

# The former writer is now a standby and forwards the finalizer removal.
k "$writer" patch events.events.k8s.io "$event_name" --type=merge -p '{"metadata":{"finalizers":[]}}' >/dev/null
deletion_rv=
for event_path in "$event_core" "$event_v1"; do
    deleted=$(k "$standby" get --raw "$event_path?watch=true&resourceVersion=$event_rv&fieldSelector=metadata.name%3D$event_name&timeoutSeconds=1" |
        jq -ser --arg uid "$event_uid" 'select(length == 1 and .[0].type == "DELETED" and .[0].object.metadata.uid == $uid) | .[0].object.metadata.resourceVersion')
    [[ -z "$deletion_rv" || "$deletion_rv" == "$deleted" ]]
    deletion_rv=$deleted
done

# Crash the new writer with clients active on both ports. The remaining
# frontend serves committed reads while waiting for natural lease expiry.
writer=$(writer_index)
standby=$((3 - writer))
k "$writer" create cm before-crash >/dev/null
for i in 1 2; do
    (
        for n in $(seq 1 12); do
            if k "$i" create cm "multi-traffic-$i-$n" >/dev/null 2>&1; then
                touch "$WORK/ack-$i-$n"
            fi
            sleep 0.08
        done
    ) &
    traffic_pids[$i]=$!
done
for _ in $(seq 1 35); do compgen -G "$WORK/ack-*" >/dev/null && break; sleep 0.03; done
compgen -G "$WORK/ack-*" >/dev/null
seconds=$SECONDS
kill -KILL "${multi_pids[$writer]}"
wait "${multi_pids[$writer]}" 2>/dev/null || true
multi_pids[$writer]=
k "$standby" get cm before-crash >/dev/null
wait_writer "$standby"
node_session "$(port_for "$standby")"
echo "external etcd writer recovered in $((SECONDS-seconds))s after SIGKILL"
for i in 1 2; do wait "${traffic_pids[$i]}"; done
traffic_pids=()
for ack in "$WORK"/ack-*; do k "$standby" get cm "multi-traffic-${ack##*ack-}" >/dev/null; done
k "$standby" create -f - >/dev/null <<'JSON'
{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"after-failover","labels":{"suite":"etcd-multi"}}}
JSON
k "$standby" get --raw "/api/v1/namespaces/default/configmaps?watch=true&resourceVersion=$start_rv&labelSelector=suite%3Detcd-multi&timeoutSeconds=2" \
    | jq -se '[.[] | select(.type == "ADDED") | .object.metadata.name] == ["before-failover","after-failover"]'
k "$standby" create -f - -o json <<JSON | jq -e '.status.authenticated and .status.user.username == "system:serviceaccount:default:survivor"'
{"apiVersion":"authentication.k8s.io/v1","kind":"TokenReview","spec":{"token":"$sa_token"}}
JSON
k "$standby" create deployment after-failover --image=nginx --replicas=2 >/dev/null
for _ in $(seq 1 60); do
    if k "$standby" get pods -l app=after-failover -o json | jq -e '(.items | length) == 2' >/dev/null; then break; fi
    sleep 0.15
done
k "$standby" get replicaset -l app=after-failover -o json | jq -e '(.items | length) == 1'
k "$standby" get pods -l app=after-failover -o json | jq -e '(.items | length) == 2'

# Replace a frontend from empty disks. It must authenticate kubeconfigs and
# serving certificates with the previous cluster identity.
restart_port=$api_port
[[ "$writer" != 2 ]] || restart_port=$other_port
frontend 3 "$restart_port" --etcd-api-endpoint "$stable" &
multi_pids[3]=$!
for _ in $(seq 1 90); do
    if [[ -f "$WORK/kube-3" ]] && k 3 get --raw /readyz >/dev/null 2>&1; then break; fi
    kill -0 "${multi_pids[3]}"
    sleep 0.2
done
k "$writer" get cm before-crash >/dev/null
k 3 get --raw /openid/v1/jwks | cmp -s "$WORK/shared-jwks" -
if (frontend 4 0 --etcd-api-endpoint "$stable" --cluster-cidr 10.52.0.0/16); then exit 1; fi
grep -q 'cluster settings differ' "$WORK/multi-4.log"
if (frontend 5 0); then exit 1; fi
grep -q 'uses multi-server mode' "$WORK/multi-5.log"

identity_revision=$(ctl get "$multi_prefix/v1/identity" -w json | jq -er '.kvs[0].mod_revision')
writer_revision=$(ctl get "$multi_prefix/v1/writer" -w json | jq -er '.kvs[0].mod_revision')
leases=$(ctl lease list | sort)
if (frontend 6 0 --etcd-api-endpoint "$stable" --loadbalancer-owner=external); then exit 1; fi
grep -q 'cluster settings differ' "$WORK/multi-6.log"
[[ ! -e "$WORK/multi-6/tls.json" ]]
[[ $(ctl get "$multi_prefix/v1/identity" -w json | jq -er '.kvs[0].mod_revision') == "$identity_revision" ]]
[[ $(ctl get "$multi_prefix/v1/writer" -w json | jq -er '.kvs[0].mod_revision') == "$writer_revision" ]]
[[ $(ctl lease list | sort) == "$leases" ]]
echo 'mismatched LoadBalancer ownership left the shared identity and writer lease untouched'

echo 'multi-server external etcd identity, allocations, stale writer fencing, crash failover and watch resume passed'
