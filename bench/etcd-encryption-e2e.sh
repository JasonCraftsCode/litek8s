#!/usr/bin/env bash
# Spec 12 Piece 14c: disposable etcd, real API writes, exact lists and watches.
set -euo pipefail
mode=${1:?usage: etcd-encryption-e2e.sh plain\|encrypted\|upstream /path/to/apiserver}
api=${2:?supply an absolute path to litek8s or the stock kube-apiserver}
workload=${ETCD_ENCRYPTION_SAMPLES:-200}
case "$mode" in plain|encrypted|upstream) ;; *) exit 2 ;; esac
[[ "$api" = /* && -x "$api" && "$workload" =~ ^[1-9][0-9]*$ ]]
etcd --version | sed -n '1p' | grep -Fx 'etcd Version: 3.6.5'
etcdctl version | sed -n '1p' | grep -Fx 'etcdctl version: 3.6.5'
etcdutl version | sed -n '1p' | grep -Fx 'etcdutl version: 3.6.5'
kubectl version --client -o json | jq -e '.clientVersion.gitVersion == "v1.33.13"'
if [[ "$mode" == upstream ]]; then
    "$api" --version | grep -Fx 'Kubernetes v1.33.13'
else
    "$api" --version
fi

umask 077
work=$(mktemp -d "${TMPDIR:-/tmp}/litek8s-14c.XXXXXX")
export LITEK8S_HOME="$work/home" KUBECONFIG="$work/kubeconfig"
api_pid=
standby_pid=
etcd_pid=
cleanup() {
    local rc=$?
    stop_standby
    stop_api
    stop_etcd
    if ((rc)); then
        printf 'Fixture failed. Logs and scratch data at %s\n' "$work" >&2
    else
        rm -rf "$work"
    fi
}
read -r client_port peer_port api_port standby_port < <(python3 - <<'PY'
import socket
sockets = [socket.socket() for _ in range(4)]
for sock in sockets:
    sock.bind(("127.0.0.1", 0))
print(*(sock.getsockname()[1] for sock in sockets))
PY
)
endpoint="https://127.0.0.1:$client_port"
peer="http://127.0.0.1:$peer_port"
prefix=/litek8s-spec12-14c
state="$work/state"
ns=storage-test
list="/api/v1/namespaces/$ns/secrets"

openssl req -new -newkey rsa:2048 -nodes -x509 -sha256 -days 1 -subj /CN=fixture-ca \
    -keyout "$work/ca.key" -out "$work/ca.crt" 2>"$work/cert.log"
for name in server client; do
    openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$name" \
        -keyout "$work/$name.key" -out "$work/$name.csr" 2>>"$work/cert.log"
    if [[ "$name" == server ]]; then
        printf 'subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' >"$work/extensions"
    else
        printf 'extendedKeyUsage=clientAuth\n' >"$work/extensions"
    fi
    openssl x509 -req -sha256 -days 1 -in "$work/$name.csr" -CA "$work/ca.crt" \
        -CAkey "$work/ca.key" -CAcreateserial -extfile "$work/extensions" \
        -out "$work/$name.crt" 2>>"$work/cert.log"
done
etcd_opts=(--etcd-endpoints "$endpoint" --etcd-prefix "$prefix" --etcd-ca-file "$work/ca.crt"
    --etcd-cert-file "$work/client.crt" --etcd-key-file "$work/client.key")
object_prefix="$prefix/v1/objects//secrets/$ns/"
configmap_key="$prefix/v1/objects//configmaps/$ns/plain"
if [[ "$mode" == upstream ]]; then
    object_prefix="$prefix/secrets/$ns/"
    configmap_key="$prefix/configmaps/$ns/plain"
    openssl genrsa -out "$work/sa.key" 2048 2>>"$work/cert.log"
    openssl rsa -in "$work/sa.key" -pubout -out "$work/sa.pub" 2>>"$work/cert.log"
    kubectl config set-cluster fixture --server="https://127.0.0.1:$api_port" \
        --certificate-authority="$work/ca.crt" --embed-certs >/dev/null
    kubectl config set-credentials fixture --client-certificate="$work/client.crt" \
        --client-key="$work/client.key" --embed-certs >/dev/null
    kubectl config set-context fixture --cluster=fixture --user=fixture >/dev/null
    kubectl config use-context fixture >/dev/null
fi

ctl() {
    etcdctl --endpoints "$endpoint" --cacert "$work/ca.crt" --cert "$work/client.crt" \
        --key "$work/client.key" --command-timeout=5s "$@"
}
k() { kubectl --request-timeout=20s -n "$ns" "$@"; }
compact_prefix() {
    local revision
    revision=$(ctl get "$prefix/" --prefix --consistency=l --keys-only --limit=1 -w json |
        jq -er '.header.revision | select(. > 0)')
    ctl compact "$revision"
}
secret_mod_revision() {
    ctl get "$object_prefix$1" -w json | jq -er '.kvs[0].mod_revision | select(. > 0)'
}
start_etcd() {
    etcd --data-dir "$1" --listen-client-urls "$endpoint" --advertise-client-urls "$endpoint" \
        --listen-peer-urls "$peer" --initial-advertise-peer-urls "$peer" --initial-cluster "default=$peer" \
        --cert-file "$work/server.crt" --key-file "$work/server.key" --trusted-ca-file "$work/ca.crt" \
        --client-cert-auth >>"$work/etcd.log" 2>&1 &
    etcd_pid=$!
    for _ in $(seq 1 40); do
        ctl endpoint status >/dev/null 2>&1 && return
        kill -0 "$etcd_pid" && sleep 0.25
    done
    return 1
}
stop_etcd() {
    if [[ -n "$etcd_pid" ]]; then
        kill "$etcd_pid" 2>/dev/null || true
        wait "$etcd_pid" 2>/dev/null || true
        etcd_pid=
    fi
}
launch_api() {
    local log=$1; shift
    if [[ "$mode" == upstream ]]; then
        "$api" --secure-port "$api_port" --bind-address=127.0.0.1 --watch-cache=false \
            --tls-cert-file "$work/server.crt" --tls-private-key-file "$work/server.key" \
            --client-ca-file "$work/ca.crt" --authorization-mode=AlwaysAllow \
            --service-account-key-file "$work/sa.pub" --service-account-signing-key-file "$work/sa.key" \
            --service-account-issuer=https://kubernetes.default.svc --service-cluster-ip-range=10.96.0.0/24 \
            --etcd-compaction-interval=0 --etcd-servers "$endpoint" --etcd-prefix "$prefix" \
            --etcd-cafile "$work/ca.crt" --etcd-certfile "$work/client.crt" --etcd-keyfile "$work/client.key" \
            "$@" >"$log" 2>&1 &
    else
        "$api" apiserver --listen "127.0.0.1:$api_port" --data-dir "$state" --kubeconfig "$KUBECONFIG" \
            --no-node --no-cluster-dns --in-cluster-port=0 --storage-backend=etcd \
            "${etcd_opts[@]}" "$@" >"$log" 2>&1 &
    fi
    api_pid=$!
}
start_api() {
    launch_api "$work/api.log" "$@"
    for _ in $(seq 1 120); do
        kubectl --request-timeout=1s get --raw /readyz >/dev/null 2>&1 && return
        kill -0 "$api_pid" && sleep 0.25
    done
    return 1
}
stop_api() {
    if [[ -n "$api_pid" ]]; then
        kill "$api_pid" 2>/dev/null || true
        wait "$api_pid" 2>/dev/null || true
        api_pid=
    fi
}
standby_k() { k --kubeconfig="$work/standby-kubeconfig" "$@"; }
start_standby() {
    "$api" apiserver --listen "127.0.0.1:$standby_port" --data-dir "$work/standby-identity" \
        --kubeconfig "$work/standby-kubeconfig" --no-node --no-cluster-dns --in-cluster-port=0 \
        --storage-backend=etcd "${etcd_opts[@]}" --etcd-api-endpoint "127.0.0.1:$api_port" \
        --encryption-provider-config "$work/standby-$1.yaml" >"$work/standby.log" 2>&1 &
    standby_pid=$!
    for _ in $(seq 1 120); do
        standby_k get --raw /readyz >/dev/null 2>&1 && return
        kill -0 "$standby_pid" && sleep 0.25
    done
    return 1
}
stop_standby() {
    if [[ -n "$standby_pid" ]]; then
        kill "$standby_pid" 2>/dev/null || true
        wait "$standby_pid" 2>/dev/null || true
        standby_pid=
    fi
}
start_frontends() {
    install -m 0600 "$work/$1.yaml" "$work/standby-$1.yaml"
    start_api --etcd-api-endpoint "127.0.0.1:$api_port" --encryption-provider-config "$work/$1.yaml"
    start_standby "$1"
}
reject_api() {
    local pattern=$1; shift
    launch_api "$work/rejected.log" "$@"
    for _ in $(seq 1 40); do
        if ! kill -0 "$api_pid" 2>/dev/null; then
            if wait "$api_pid"; then return 1; fi
            api_pid=
            grep -F "$pattern" "$work/rejected.log"
            return
        fi
        sleep 0.25
    done
    return 1
}
policy() {
    local name=$1; shift
    {
        printf '%s\n' 'apiVersion: apiserver.config.k8s.io/v1' 'kind: EncryptionConfiguration' \
            'resources:' '- resources: [secrets]' '  providers:' '  - aesgcm:' '      keys:'
        while (( $# > 1 )); do
            printf '      - name: %s\n        secret: %s\n' "$1" "$2"
            shift 2
        done
        if (( $# )); then printf '  - identity: {}\n'; fi
    } >"$work/$name.yaml"
}
rewrite() {
    "$api" storage rewrite-etcd --data-dir "$state" "${etcd_opts[@]}" \
        --encryption-provider-config "$work/$1.yaml"
}
api_rewrite() {
    local objects
    objects=$(k get secrets -o json | jq -c '.items[]')
    # Stock Kubernetes re-encodes stored values as they are replaced.
    while IFS= read -r object; do
        k replace -f - <<<"$object" >/dev/null
    done <<<"$objects"
}
format_is() {
    ctl get "$object_prefix" --prefix --sort-by=KEY -w json >"$work/raw.json"
    python3 - "$work/raw.json" "$@" <<'PY'
import base64
import json
import sys

with open(sys.argv[1], encoding="utf-8") as f:
    kvs = json.load(f)["kvs"]
assert len(kvs) >= 2
formats = sys.argv[2:]
if len(formats) == 1:
    formats *= len(kvs)
assert len(kvs) == len(formats)
for kv, storage_format in zip(kvs, formats):
    value = base64.b64decode(kv["value"])
    if storage_format == "plain":
        assert b"fixture-metadata-marker" in value
    else:
        assert value.startswith(f"k8s:enc:aesgcm:v1:{storage_format}:".encode())
        assert b"fixture-metadata-marker" not in value
        assert b"fixture-payload-" not in value
        assert base64.b64encode(b"fixture-payload") not in value
PY
    ctl get "$configmap_key" --print-value-only | grep -aqF 'unselected-marker'
}
exact_list_expired() {
    if k get --raw "$list?resourceVersion=$1&resourceVersionMatch=Exact" >"$work/expired-list.log" 2>&1; then
        return 1
    fi
    grep -Ei 'Expired|too old resource version' "$work/expired-list.log"
}
assert_secret() {
    k get secret a -o json | jq -e --arg uid "$uid" '
        .metadata.uid == $uid and
        .metadata.annotations.fixture == "fixture-metadata-marker" and
        (.data.value | @base64d) == "fixture-payload-a"
    ' >/dev/null
}
pages() {
    local first token rv
    first=$(k get --raw "$list?limit=1")
    token=$(jq -er '.metadata.continue | @uri' <<<"$first")
    rv=$(jq -er '.metadata.resourceVersion' <<<"$first")
    jq -e '.items[0].metadata.name == "a"' <<<"$first" >/dev/null
    k patch secret c --type=merge -p '{"metadata":{"annotations":{"revision":"replacement"}}}' >/dev/null
    k delete secret e --wait=false >/dev/null
    k get --raw "$list?limit=2&continue=$token" | jq -e --arg rv "$rv" '
        .metadata.resourceVersion == $rv and
        [.items[] | [.metadata.name, .metadata.annotations.revision]] == [["c","original"],["e","original"]]
    ' >/dev/null
    k get --raw "$list?watch=true&resourceVersion=$rv&timeoutSeconds=1" |
        jq -se '
            [.[] | [.type, .object.metadata.name, .object.metadata.annotations.revision]] ==
                [["MODIFIED","c","replacement"],["DELETED","e","original"]]
        ' >/dev/null
}
probe() {
    kubectl config view --raw --minify -o json >"$work/client.json"
    python3 "$(dirname "$0")/etcd-encryption-probe.py" "$work/client.json" "$list" "$workload" "$1"
}

trap cleanup EXIT
start_etcd "$work/etcd"
start_api
k create namespace "$ns" >/dev/null
for name in a c e; do
    k create secret generic "$name" --from-literal="value=fixture-payload-$name" >/dev/null
    k annotate secret "$name" fixture=fixture-metadata-marker revision=original >/dev/null
done
k create configmap plain --from-literal=value=unselected-marker >/dev/null
uid=$(k get secret a -o jsonpath='{.metadata.uid}')
format_is plain
old=$(openssl rand -base64 32)
new=$(openssl rand -base64 32)
policy old-fallback old "$old" identity
policy old-only old "$old"
policy rotate new "$new" old "$old"
policy new-only new "$new"
policy wrong-old old "$new"
unset old new

if [[ "$mode" == encrypted ]]; then
    legacy_rv=$(k get --raw "$list" | jq -er '.metadata.resourceVersion')
    if rewrite old-fallback >"$work/fence.log" 2>&1; then exit 1; fi
    grep -F 'owns the etcd prefix writer lease' "$work/fence.log"
    stop_api
    reject_api 'identity provider' --encryption-provider-config "$work/old-only.yaml"
    format_is plain
    start_api --encryption-provider-config "$work/old-fallback.yaml"
    assert_secret
    stop_api
    rewrite old-fallback | grep -Fx 'rewrote 3 objects in etcd'
    rewrite old-fallback | grep -Fx 'rewrote 0 objects in etcd'
    start_api --encryption-provider-config "$work/old-fallback.yaml"
    k get --raw "$list?resourceVersion=$legacy_rv&resourceVersionMatch=Exact" |
        jq -e --arg rv "$legacy_rv" '.metadata.resourceVersion == $rv and (.items | length) == 3' >/dev/null
    compact_prefix
    stop_api
    start_api --encryption-provider-config "$work/old-only.yaml"
    format_is old
elif [[ "$mode" == upstream ]]; then
    stop_api
    start_api --encryption-provider-config "$work/old-fallback.yaml"
    assert_secret
    api_rewrite
    format_is old
else
    stop_api
    start_api
fi
assert_secret
pages
probe initial
before_restore=$(k get --raw "$list" | jq -er '.metadata.resourceVersion')
stop_api
ctl snapshot save "$work/old.db"

if [[ "$mode" == encrypted ]]; then
    reject_api 'missing decryption key' --encryption-provider-config "$work/new-only.yaml"
    # Leave mixed key versions across the server restart, then replace only
    # stale values. The on-demand exact list still sees the old ciphertext.
    start_api --encryption-provider-config "$work/rotate.yaml"
    old_rv=$(k get --raw "$list" | jq -er '.metadata.resourceVersion')
    probe mixed
    stop_api
    rewrite rotate | grep -Fx 'rewrote 1 objects in etcd'
    start_api --encryption-provider-config "$work/rotate.yaml"
    k get --raw "$list?resourceVersion=$old_rv&resourceVersionMatch=Exact" |
        jq -e --arg rv "$old_rv" '.metadata.resourceVersion == $rv and (.items | length) == 2' >/dev/null
    compact_prefix
    stop_api
    start_api --encryption-provider-config "$work/new-only.yaml"
    format_is new
    exact_list_expired "$old_rv"
elif [[ "$mode" == upstream ]]; then
    start_api --encryption-provider-config "$work/rotate.yaml"
    probe mixed
    api_rewrite
    stop_api
    start_api --encryption-provider-config "$work/new-only.yaml"
    format_is new
else
    start_api
    probe mixed
    stop_api
    start_api
fi
assert_secret
probe rotated
stop_api

if [[ "$mode" == encrypted ]]; then
    # Copy an authentic value under another key and check path authentication.
    ctl get "${object_prefix}a" -w json | jq -er '.kvs[0].value' >"$work/cipher.b64"
    python3 -c 'import base64, sys; sys.stdout.buffer.write(base64.b64decode(sys.stdin.read()))' \
        <"$work/cipher.b64" | ctl put "${object_prefix}copied" >/dev/null
    reject_api 'failed authentication' --encryption-provider-config "$work/new-only.yaml"
    ctl del "${object_prefix}copied" >/dev/null
    reject_api 'requires --encryption-provider-config'
    format_is new
fi

stop_etcd
etcdutl snapshot restore "$work/old.db" --data-dir "$work/etcd-restored" \
    --initial-advertise-peer-urls "$peer" --initial-cluster "default=$peer" \
    --initial-cluster-token restored-fixture --bump-revision 10000 --mark-compacted
start_etcd "$work/etcd-restored"
if [[ "$mode" != upstream ]]; then
    reject_api 'belongs to a different etcd cluster or prefix'
    mkdir "$work/restored"
    install -m 0600 "$state/sa.key" "$state/tls.json" "$state/join-token" "$work/restored/"
    state="$work/restored"
fi
if [[ "$mode" == encrypted ]]; then
    reject_api 'missing decryption key' --encryption-provider-config "$work/new-only.yaml"
    reject_api 'failed authentication' --encryption-provider-config "$work/wrong-old.yaml"
fi
if [[ "$mode" == plain ]]; then
    start_api
    format_is plain
else
    start_api --encryption-provider-config "$work/old-only.yaml"
    format_is old
fi
assert_secret
[[ $(k get --raw "$list" | jq -er '.metadata.resourceVersion') -gt 10000 ]]
if k get --raw "$list?watch=true&resourceVersion=$before_restore&timeoutSeconds=2" >"$work/expired-watch.log" 2>&1; then
    jq -se 'any(.[]; .type == "ERROR" and .object.code == 410)' "$work/expired-watch.log" >/dev/null
else
    grep -Ei 'Expired|too old resource version' "$work/expired-watch.log"
fi
probe restored

if [[ "$mode" == encrypted ]]; then
    stop_api
    "$api" storage export-etcd --output "$work/archive.json" --data-dir "$state" \
        --encryption-provider-config "$work/old-only.yaml" "${etcd_opts[@]}"
    prefix="$prefix-import"
    etcd_opts[3]="$prefix"
    object_prefix="$prefix/v1/objects//secrets/$ns/"
    configmap_key="$prefix/v1/objects//configmaps/$ns/plain"
    state="$work/import-identity"
    "$api" storage import-etcd --input "$work/archive.json" --data-dir "$state" \
        --encryption-provider-config "$work/old-only.yaml" "${etcd_opts[@]}"
    start_api --encryption-provider-config "$work/old-only.yaml"
    assert_secret
    format_is old
    imported_rv=$(k get --raw "$list" | jq -er '.metadata.resourceVersion')
    import_base=$(jq -er '.revision | select(. > 0)' "$work/archive.json")
    a_before=$(secret_mod_revision a)
    c_before=$(secret_mod_revision c)
    [[ $(k get secret a -o jsonpath='{.metadata.resourceVersion}') -eq $((a_before + import_base)) ]]
    stop_api

    # Run the offline rewrite with a test callback that revokes its real lease
    # immediately after the first committed replacement. Retry with the CLI.
    LITEK8S_REWRITE_FIXTURE_DIR="$work" LITEK8S_REWRITE_FIXTURE_PORT="$client_port" \
        "$(dirname "$0")/../dev/cargo" test --locked --manifest-path "$(dirname "$0")/../Cargo.toml" --lib \
        kube::etcd::migration::tests::rewrite_ -- --ignored
    format_is new old
    a_rewritten=$(secret_mod_revision a)
    [[ $a_rewritten -gt $a_before && $(secret_mod_revision c) -eq $c_before ]]
    rewrite rotate | grep -Fx 'rewrote 1 objects in etcd'
    [[ $(secret_mod_revision a) -eq $a_rewritten && $(secret_mod_revision c) -gt $c_before ]]
    format_is new

    start_api --encryption-provider-config "$work/rotate.yaml"
    k get --raw "$list?resourceVersion=$imported_rv&resourceVersionMatch=Exact" |
        jq -e --arg rv "$imported_rv" '.metadata.resourceVersion == $rv and (.items | length) == 2' >/dev/null
    stop_api
    compact_prefix
    start_api --encryption-provider-config "$work/new-only.yaml"
    assert_secret
    format_is new
    exact_list_expired "$imported_rv"

    stop_api
    prefix=/litek8s-spec12-14c-multi
    etcd_opts[3]="$prefix"
    object_prefix="$prefix/v1/objects//secrets/$ns/"
    configmap_key="$prefix/v1/objects//configmaps/$ns/plain"
    state="$work/multi-identity"
    start_frontends old-only
    k create namespace "$ns" >/dev/null
    k create configmap plain --from-literal=value=unselected-marker >/dev/null
    standby_k create secret generic a --from-literal=value=fixture-payload-a >/dev/null
    stop_standby
    stop_api

    start_frontends rotate
    multi_rv=$(standby_k get --raw "$list" | jq -er '.metadata.resourceVersion')
    standby_k create secret generic c --from-literal=value=fixture-payload-c >/dev/null
    [[ $(k get secret c -o jsonpath='{.metadata.name}') == c ]]
    stop_api
    for _ in $(seq 1 120); do
        standby_k get --raw /readyz >/dev/null 2>&1 && break
        kill -0 "$standby_pid" && sleep 0.25
    done
    standby_k patch secret c --type=merge -p '{"metadata":{"annotations":{"after-failover":"true"}}}' >/dev/null
    [[ $(standby_k get secret a -o jsonpath='{.metadata.name}') == a ]]
    format_is old new
    if rewrite rotate >"$work/multi-fence.log" 2>&1; then exit 1; fi
    grep -F 'owns the etcd prefix writer lease' "$work/multi-fence.log"
    stop_standby

    rewrite rotate | grep -Fx 'rewrote 1 objects in etcd'
    rewrite rotate | grep -Fx 'rewrote 0 objects in etcd'
    format_is new
    compact_prefix
    start_frontends new-only
    [[ $(standby_k get secret a -o jsonpath='{.metadata.name}') == a ]]
    [[ $(k get secret c -o jsonpath='{.metadata.annotations.after-failover}') == true ]]
    exact_list_expired "$multi_rv"
    printf 'Two etcd frontends passed key rotation and writer failover\n'
fi
printf 'Piece 14c fixture passed (%s)\n' "$mode"
