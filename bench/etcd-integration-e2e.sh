#!/usr/bin/env bash
# Real etcd 3.6.5 with mTLS and prefix-scoped access on throwaway data.
set -euo pipefail
LK=${1:?usage: etcd-integration-e2e.sh /path/to/litek8s [--multi-server-only]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d "${TMPDIR:-/tmp}/litek8s-etcd-e2e.XXXXXX")
export LITEK8S_HOME="$WORK/home" KUBECONFIG="$WORK/kubeconfig"
umask 077
api_pid=
etcd_pid=
proxy_pid=
pending_delete_pid=
multi_pids=()
traffic_pids=()
cleanup() {
    local rc=$?
    for pid in "$pending_delete_pid" ${traffic_pids[@]+"${traffic_pids[@]}"} ${multi_pids[@]+"${multi_pids[@]}"} "$api_pid" "$proxy_pid" "$etcd_pid"; do
        if [[ -n "$pid" ]]; then kill -CONT "$pid" 2>/dev/null || true; kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    if [[ "$rc" != 0 ]]; then
        tail -12 "$WORK/api.log" "$WORK"/multi-*.log "$WORK/etcd.log" 2>/dev/null | sed -E 's/(--token ).*/\1[redacted]/' || true
        echo "logs kept at $WORK" >&2
    else
        rm -rf "$WORK"
    fi
}
trap cleanup EXIT

etcd --version | sed -n '1p' | grep -Fx 'etcd Version: 3.6.5'
kubectl version --client
read -r client_port peer_port api_port other_port proxy_port webhook_port < <(python3 - <<'PY'
import socket
sockets = [socket.socket() for _ in range(6)]
for sock in sockets:
    sock.bind(('127.0.0.1', 0))
print(*(sock.getsockname()[1] for sock in sockets))
PY
)
endpoint="https://127.0.0.1:$client_port"
peer="http://127.0.0.1:$peer_port"
prefix=/litek8s-spec11
openssl req -new -newkey rsa:2048 -nodes -x509 -sha256 -days 1 -subj /CN=fixture-ca -keyout "$WORK/ca.key" -out "$WORK/ca.crt" 2>/dev/null
for name in server root litek8s; do
    openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$name" -keyout "$WORK/$name.key" -out "$WORK/$name.csr" 2>/dev/null
    if [[ "$name" == server ]]; then
        printf 'subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' >"$WORK/extensions"
    else
        printf 'extendedKeyUsage=clientAuth\n' >"$WORK/extensions"
    fi
    openssl x509 -req -sha256 -days 1 -in "$WORK/$name.csr" -CA "$WORK/ca.crt" -CAkey "$WORK/ca.key" -CAcreateserial -extfile "$WORK/extensions" -out "$WORK/$name.crt" 2>/dev/null
done

ctl() {
    etcdctl --endpoints "$endpoint" --cacert "$WORK/ca.crt" --cert "$WORK/root.crt" --key "$WORK/root.key" --command-timeout=2s "$@"
}

start_etcd() {
    local data_dir=${1:-"$WORK/etcd"}
    etcd --data-dir "$data_dir" --listen-client-urls "$endpoint" --advertise-client-urls "$endpoint" \
        --listen-peer-urls "$peer" --initial-advertise-peer-urls "$peer" --initial-cluster "default=$peer" \
        --cert-file "$WORK/server.crt" --key-file "$WORK/server.key" --trusted-ca-file "$WORK/ca.crt" \
        --client-cert-auth >"$WORK/etcd.log" 2>&1 &
    etcd_pid=$!
    for _ in $(seq 1 40); do ctl endpoint status >/dev/null 2>&1 && return; sleep 0.25; done
    return 1
}

stop_api() {
    kill "$api_pid"
    wait "$api_pid" 2>/dev/null || true
    api_pid=
}

wait_api() {
    for _ in $(seq 1 90); do
        if kubectl --request-timeout=1s get --raw /readyz >/dev/null 2>&1; then return; fi
        kill -0 "$api_pid" 2>/dev/null || return 1
        sleep 0.25
    done
    return 1
}

start_api() {
    "$LK" apiserver --listen "127.0.0.1:$api_port" --data-dir "$1" --kubeconfig "$KUBECONFIG" \
        --no-node --no-cluster-dns --in-cluster-port=0 "${@:2}" >"$WORK/api.log" 2>&1 &
    api_pid=$!
    wait_api
}

reject_server() {
    local log=$1 pattern=$2
    "$LK" apiserver --no-node --no-cluster-dns --in-cluster-port=0 --listen "127.0.0.1:$other_port" \
        --storage-backend=etcd "${@:3}" >"$log" 2>&1 &
    local pid=$!
    for _ in $(seq 1 40); do
        if ! kill -0 "$pid" 2>/dev/null; then break; fi
        sleep 0.2
    done
    if kill -0 "$pid" 2>/dev/null; then
        kill "$pid"
        wait "$pid" 2>/dev/null || true
        echo "etcd startup unexpectedly accepted: $pattern" >&2
        return 1
    fi
    if wait "$pid"; then return 1; fi
    grep "$pattern" "$log"
}

start_etcd
ctl user add root --no-password
ctl user grant-role root root
ctl user add litek8s --no-password
ctl role add litek8s
ctl role grant-permission litek8s readwrite "$prefix/" --prefix
ctl user grant-role litek8s litek8s
ctl auth enable

# Terminate only the API server's etcd connection during a compaction.
# etcdctl reaches the same server directly over its independent connection.
python3 - "$proxy_port" "$client_port" "$webhook_port" "$WORK" <<'PY' &
import asyncio
import json
from pathlib import Path
import ssl
import sys
import time

listen, target, webhook_port = map(int, sys.argv[1:4])
work = Path(sys.argv[4])
partition = work / "partition"
stall = work / "stall"
delay_until = 0.0

async def relay(reader, writer, upstream=False):
    while data := await reader.read(65536):
        if not upstream:
            while stall.exists() or delay_until > time.monotonic():
                await asyncio.sleep(0.05)
        writer.write(data)
        await writer.drain()

async def disconnect():
    while not partition.exists():
        await asyncio.sleep(0.05)

async def connect(reader, writer):
    if partition.exists():
        writer.close()
        return
    try:
        upstream, downstream = await asyncio.open_connection("127.0.0.1", target)
    except OSError:
        writer.close()
        return
    tasks = [asyncio.create_task(coro) for coro in (
        relay(reader, downstream, True), relay(upstream, writer), disconnect(),
    )]
    await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    for task in tasks:
        task.cancel()
    await asyncio.gather(*tasks, return_exceptions=True)
    downstream.close()
    writer.close()

async def admit(reader, writer):
    global delay_until
    try:
        header = (await reader.readuntil(b"\r\n\r\n")).decode("ascii")
        length = next(int(line.split(":", 1)[1]) for line in header.splitlines()
                      if line.lower().startswith("content-length:"))
        request = json.loads(await reader.readexactly(length))["request"]
        path = header.split()[1].split("?", 1)[0]
        if path in ("/pause-delete", "/pause-writer"):
            name = path.removeprefix("/pause-")
            first = work / f"{name}-paused"
            if not first.exists():
                first.touch()
                while not (work / f"release-{name}").exists():
                    await asyncio.sleep(0.02)
        else:
            # Delay the response after the transaction reaches real etcd.
            delay_until = time.monotonic() + 3.75
        body = json.dumps({"apiVersion": "admission.k8s.io/v1", "kind": "AdmissionReview",
                           "response": {"uid": request["uid"], "allowed": True}}).encode()
        writer.write(f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode() + body)
        await writer.drain()
    finally:
        writer.close()

async def main():
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(work / "server.crt", work / "server.key")
    webhook = await asyncio.start_server(admit, "127.0.0.1", webhook_port, ssl=tls)
    server = await asyncio.start_server(connect, "127.0.0.1", listen)
    async with server, webhook:
        await asyncio.gather(server.serve_forever(), webhook.serve_forever())

asyncio.run(main())
PY
proxy_pid=$!
for _ in $(seq 1 40); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$proxy_port") 2>/dev/null; then break; fi
    sleep 0.1
done
if [[ "${2:-}" == --multi-server-only ]]; then
    source "$ROOT/bench/etcd-multi-server-cases.sh"
    exit 0
fi

etcd_opts=(--etcd-endpoints "https://127.0.0.1:$proxy_port" --etcd-prefix "$prefix" --etcd-ca-file "$WORK/ca.crt" --etcd-cert-file "$WORK/litek8s.crt" --etcd-key-file "$WORK/litek8s.key")
start_api "$WORK/wal"
kubectl create cm migrate --from-literal=revision=before
kubectl patch cm migrate --type=merge -p '{"metadata":{"finalizers":["fixture.litek8s.dev/keep"]}}'
kubectl create role read-fixture --verb=get --resource=configmaps
old_uid=$(kubectl get cm migrate -o jsonpath='{.metadata.uid}')
ca_data() { kubectl config view --raw --minify -o jsonpath='{.clusters[0].cluster.certificate-authority-data}'; }
old_ca=$(ca_data)
kubectl get cm migrate -o json >"$WORK/stale.json"
stop_api
"$LK" storage export-local --wal "$WORK/wal/objects.wal" --output "$WORK/source.json"
mkdir "$WORK/state"
install -m 0600 "$WORK/wal/sa.key" "$WORK/wal/tls.json" "$WORK/wal/join-token" "$WORK/state/"
"$LK" storage import-etcd --input "$WORK/source.json" --data-dir "$WORK/state" "${etcd_opts[@]}"

start_api "$WORK/state" --storage-backend=etcd "${etcd_opts[@]}"
[[ $(ca_data) == "$old_ca" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.metadata.uid}') == "$old_uid" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.metadata.finalizers[0]}') == fixture.litek8s.dev/keep ]]
if kubectl replace -f "$WORK/stale.json" >"$WORK/stale.log" 2>&1; then exit 1; fi
grep -i 'conflict\|object has been modified' "$WORK/stale.log"
[[ ! -e "$WORK/state/objects.wal" ]]
reject_server "$WORK/second.log" 'owns the etcd prefix writer lease' --data-dir "$WORK/second" "${etcd_opts[@]}"
bad_tls_opts=("${etcd_opts[@]}")
bad_tls_opts[1]="https://localhost:$proxy_port"
reject_server "$WORK/bad-tls.log" 'TLS handshake' --data-dir "$WORK/bad-tls" "${bad_tls_opts[@]}"

ca_bundle=$(base64 <"$WORK/ca.crt" | tr -d '\n')
kubectl apply -f - <<YAML
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingWebhookConfiguration
metadata: {name: etcd-lost-response}
webhooks:
- name: lost-response.fixture.litek8s.dev
  admissionReviewVersions: [v1]
  sideEffects: None
  failurePolicy: Fail
  clientConfig:
    url: https://127.0.0.1:$webhook_port/validate
    caBundle: $ca_bundle
  objectSelector:
    matchLabels: {etcd-fixture: lost-response}
  rules:
  - apiGroups: [""]
    apiVersions: [v1]
    resources: [configmaps]
    operations: [CREATE]
YAML
kubectl create --request-timeout=15s -f - <<'YAML'
apiVersion: v1
kind: ConfigMap
metadata:
  name: lost-response
  labels: {etcd-fixture: lost-response}
data: {result: committed}
YAML
grep 'confirmed committed transaction after losing its response' "$WORK/api.log"
# Dropping the response can also interrupt the writer lease keepalive.
# Require recovery before reading the result, without retrying the create.
wait_api
[[ $(kubectl get cm lost-response -o jsonpath='{.data.result}') == committed ]]
kubectl delete validatingwebhookconfiguration etcd-lost-response

kubectl apply -f - <<YAML
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingWebhookConfiguration
metadata: {name: etcd-delete-precondition}
webhooks:
- name: delete-precondition.fixture.litek8s.dev
  admissionReviewVersions: [v1]
  timeoutSeconds: 20
  sideEffects: None
  failurePolicy: Fail
  clientConfig:
    url: https://127.0.0.1:$webhook_port/pause-delete
    caBundle: $ca_bundle
  objectSelector:
    matchLabels: {etcd-fixture: delete-precondition}
  rules:
  - apiGroups: [""]
    apiVersions: [v1]
    resources: [configmaps]
    operations: [DELETE]
YAML
kubectl create configmap replace-during-delete
kubectl label configmap replace-during-delete etcd-fixture=delete-precondition
previous_uid=$(kubectl get configmap replace-during-delete -o jsonpath='{.metadata.uid}')
kubectl config view --raw --minify -o json | python3 -c '
import base64, json, sys
from pathlib import Path
work = Path(sys.argv[1])
config = json.load(sys.stdin)
for name, value in [
    ("ca", config["clusters"][0]["cluster"]["certificate-authority-data"]),
    ("cert", config["users"][0]["user"]["client-certificate-data"]),
    ("key", config["users"][0]["user"]["client-key-data"]),
]:
    (work / ("api-" + name + ".pem")).write_bytes(base64.b64decode(value))
' "$WORK"
curl -sS --max-time 15 -o "$WORK/delete-result.json" -w '%{http_code}' -X DELETE \
    --cacert "$WORK/api-ca.pem" --cert "$WORK/api-cert.pem" --key "$WORK/api-key.pem" \
    -H 'Content-Type: application/json' --data "{\"preconditions\":{\"uid\":\"$previous_uid\"}}" \
    "https://127.0.0.1:$api_port/api/v1/namespaces/default/configmaps/replace-during-delete" >"$WORK/delete-code" &
pending_delete_pid=$!
for _ in $(seq 1 50); do
    if [[ -e "$WORK/delete-paused" ]]; then break; fi
    sleep 0.1
done
test -e "$WORK/delete-paused"
kubectl delete configmap replace-during-delete --wait=false
kubectl create configmap replace-during-delete
replacement_uid=$(kubectl get configmap replace-during-delete -o jsonpath='{.metadata.uid}')
[[ "$replacement_uid" != "$previous_uid" ]]
touch "$WORK/release-delete"
wait "$pending_delete_pid"
pending_delete_pid=
[[ $(cat "$WORK/delete-code") == 409 ]]
[[ $(kubectl get configmap replace-during-delete -o jsonpath='{.metadata.uid}') == "$replacement_uid" ]]
kubectl delete validatingwebhookconfiguration etcd-delete-precondition

for cm in a c e; do
    kubectl create configmap "page-$cm" --from-literal=value=original
    kubectl label configmap "page-$cm" etcd-fixture=pagination
done
page_path='/api/v1/namespaces/default/configmaps?labelSelector=etcd-fixture%3Dpagination'
first_page=$(kubectl get --raw "$page_path&limit=1")
continuation=$(jq -er '.metadata.continue | @uri' <<<"$first_page")
jq -e '.items[0].metadata.name == "page-a"' <<<"$first_page"
kubectl patch configmap page-c --type=merge -p '{"data":{"value":"replacement"}}'
kubectl delete configmap page-e
kubectl create configmap page-b
kubectl label configmap page-b etcd-fixture=pagination
following_page=$(kubectl get --raw "$page_path&limit=5&continue=$continuation")
jq -e --arg rv "$(jq -r '.metadata.resourceVersion' <<<"$first_page")" '
    .metadata.resourceVersion == $rv and
    [.items[] | [.metadata.name, .data.value]] == [["page-c","original"],["page-e","original"]]
' <<<"$following_page"

for namespace in review-page review-page-extra; do
    kubectl create namespace "$namespace"
    kubectl -n "$namespace" create configmap sample
    kubectl -n "$namespace" label configmap sample etcd-fixture=namespace-order
done
all_pages='/api/v1/configmaps?labelSelector=etcd-fixture%3Dnamespace-order&limit=1'
namespace_page=$(kubectl get --raw "$all_pages")
jq -e '.items[0].metadata.namespace == "review-page"' <<<"$namespace_page"
namespace_token=$(jq -er '.metadata.continue | @uri' <<<"$namespace_page")
kubectl get --raw "$all_pages&continue=$namespace_token" |
    jq -e '.items[0].metadata.namespace == "review-page-extra"'
kubectl delete namespace review-page review-page-extra

kubectl create configmap release-space
# A gRPC AlarmRequest with action=ACTIVATE and alarm=NOSPACE.
printf '\x00\x00\x00\x00\x04\x08\x01\x18\x01' | curl -fsS --http2 \
    --cacert "$WORK/ca.crt" --cert "$WORK/root.crt" --key "$WORK/root.key" \
    -H 'Content-Type: application/grpc' -H 'TE: trailers' --data-binary @- \
    "$endpoint/etcdserverpb.Maintenance/Alarm" >/dev/null
ctl alarm list | grep 'NOSPACE'
kubectl delete configmap release-space --wait=false
ctl alarm disarm >/dev/null
[[ $(kubectl get configmap release-space --ignore-not-found -o name) == "" ]]

list_rv() { kubectl get --raw /api/v1/namespaces/default/configmaps | jq -r '.metadata.resourceVersion'; }
rv=$(list_rv)
ctl put /another-application/write unrelated >/dev/null
[[ $(list_rv) -gt "$rv" ]]
kubectl create cm watch-fixture --from-literal=value=observed
kubectl get --raw "/api/v1/namespaces/default/configmaps?watch=true&resourceVersion=$rv&timeoutSeconds=1" >"$WORK/watch.jsonl"
grep -q '"type":"ADDED"' "$WORK/watch.jsonl"
grep -q '"name":"watch-fixture"' "$WORK/watch.jsonl"
rv=$(list_rv)
touch "$WORK/partition"
for _ in $(seq 1 30); do
    if ! kubectl --request-timeout=1s get --raw /readyz >/dev/null 2>&1; then break; fi
    sleep 0.1
done
ctl put /another-application/write compacted >/dev/null
ctl put /another-application/write checkpoint >/dev/null
compact=$(ctl endpoint status -w json | jq -r '.[0].Status.header.revision')
ctl compact "$compact"
rm "$WORK/partition"
wait_api
if kubectl get --raw "$page_path&limit=5&continue=$continuation" >"$WORK/expired-list.log" 2>&1; then
    exit 1
fi
grep -i 'Expired\|too old resource version' "$WORK/expired-list.log"
kubectl get --raw "/api/v1/namespaces/default/configmaps?watch=true&resourceVersion=$rv&timeoutSeconds=1" >"$WORK/expired.log"
jq -e '.type == "ERROR" and .object.code == 410' "$WORK/expired.log"

# Keep the original watch connection open but stop delivering its data.
# Reads can reach the same etcd through the second endpoint.
stop_api
fallback_opts=("${etcd_opts[@]}")
fallback_opts[1]="${fallback_opts[1]},$endpoint"
start_api "$WORK/state" --storage-backend=etcd "${fallback_opts[@]}"
touch "$WORK/stall"
ctl put /another-application/write stale-watch >/dev/null
kubectl --request-timeout=12s get --raw /readyz >/dev/null || true
wait_api
grep 'watch did not catch up to a confirmed revision' "$WORK/api.log"
kubectl get configmap migrate >/dev/null
rm "$WORK/stall"

report=$("$ROOT/compat/run.sh" --tiers L0,L1 --target spec11-etcd)
printf '%s\n' "$report"
results=$(printf '%s\n' "$report" | sed -n 's/^results: //p')
jq -e -s 'length > 0 and all(.[]; .status == "pass")' "$results/results.jsonl"

kubectl patch cm migrate --type=merge -p '{"data":{"revision":"after"}}'
kill "$etcd_pid"
wait "$etcd_pid" 2>/dev/null || true
etcd_pid=
[[ $(curl -sS -o /dev/null -w '%{http_code}' --max-time 8 \
    --cacert "$WORK/api-ca.pem" --cert "$WORK/api-cert.pem" --key "$WORK/api-key.pem" \
    "https://127.0.0.1:$api_port/readyz") == 503 ]]
start_etcd
wait_api
[[ $(kubectl get cm migrate -o jsonpath='{.data.revision}') == after ]]
stop_api
start_api "$WORK/state" --storage-backend=etcd "${etcd_opts[@]}"
[[ $(kubectl get cm migrate -o jsonpath='{.data.revision}') == after ]]
stop_api

"$LK" storage export-etcd --output "$WORK/reverse.json" --data-dir "$WORK/state" "${etcd_opts[@]}"
"$LK" storage import-wal --input "$WORK/reverse.json" --data-dir "$WORK/restored"
install -m 0600 "$WORK/state/sa.key" "$WORK/state/tls.json" "$WORK/state/join-token" "$WORK/restored/"
start_api "$WORK/restored"
[[ $(ca_data) == "$old_ca" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.metadata.uid}') == "$old_uid" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.data.revision}') == after ]]
stop_api

ctl snapshot save "$WORK/snapshot.db"
etcdutl snapshot status "$WORK/snapshot.db" -w table
kill "$etcd_pid"
wait "$etcd_pid" 2>/dev/null || true
etcd_pid=
etcdutl snapshot restore "$WORK/snapshot.db" --data-dir "$WORK/etcd-restored" \
    --initial-advertise-peer-urls "$peer" --initial-cluster "default=$peer" \
    --initial-cluster-token restored-fixture --bump-revision 10000 --mark-compacted
start_etcd "$WORK/etcd-restored"
mkdir "$WORK/restored-identity"
install -m 0600 "$WORK/state/sa.key" "$WORK/state/tls.json" "$WORK/state/join-token" "$WORK/restored-identity/"
start_api "$WORK/restored-identity" --storage-backend=etcd "${etcd_opts[@]}"
[[ $(ca_data) == "$old_ca" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.metadata.uid}') == "$old_uid" ]]
[[ $(kubectl get cm migrate -o jsonpath='{.data.revision}') == after ]]
[[ $(list_rv) -gt 10000 ]]
echo 'etcd migration, TLS identity, fencing, watch revisions, outage recovery, reverse export and snapshot restore passed'
