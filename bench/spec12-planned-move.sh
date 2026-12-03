#!/usr/bin/env bash
# Exercise volume move in a running, owned Spec 12 bundled lab.
set -euo pipefail
umask 077
: "${BENCH_WORK:?}"
: "${KUBECONFIG:?}"
checkout=${1:?PVC candidate checkout}
cli=${2:?Host litek8s built from the candidate}
out=${3:?Artifact directory}
scenario=${4:-success}
case "$scenario" in
    success|unsupported-source|unsupported-target|wrong-target-hostname|finished-holder|late-source-write|changed-destination|dropped-copy-acl|changed-destination-xattr) ;;
    *) echo "unknown move scenario: $scenario" >&2; exit 2 ;;
esac
[[ "$out" == /* && -x "$cli" ]]
vm="$checkout/bench/vm.sh"
# shellcheck source=spec12-vm-state.sh
source "$checkout/bench/spec12-vm-state.sh"

if ! spec12_owns "$BENCH_WORK" bundled || ! spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"; then
    echo 'Volume move requires the owned bundled fixture and its kubeconfig' >&2
    exit 2
fi
for node in lk1 lk2 lk3; do
    attach_var="BENCH_HOST_$node"
    [[ ! -f "$BENCH_WORK/vms/$node/target" && -z "${!attach_var:-}" ]]
    pid_file="$BENCH_WORK/vms/$node/qemu.pid"
    command=$(ps -p "$(cat "$pid_file")" -o command=)
    [[ "$command" == *qemu-system-*"-pidfile $pid_file"* ]]
done
mkdir "$out"
k() { kubectl --kubeconfig "$KUBECONFIG" --request-timeout=8s "$@"; }
ns="spec12-volume-move-$RANDOM"
namespace_created=
cordoned=
runtime_node=
saved_runtime=
hostname_changed=
writer=
hold_finalizer=spec12.litek8s.dev/move-fixture

cleanup() {
    if [[ -n "$writer" ]]; then
        kill "$writer" 2>/dev/null || true
        wait "$writer" 2>/dev/null || true
    fi
    spec12_check_uid "$BENCH_WORK" "$KUBECONFIG" || return
    if [[ -n "$runtime_node" ]]; then patch_runtime "$runtime_node" "$saved_runtime" || true; fi
    if [[ -n "$hostname_changed" ]]; then k label node lk3 kubernetes.io/hostname=lk3 --overwrite || true; fi
    if [[ -n "$cordoned" ]]; then k uncordon lk1 lk3 || true; fi
    if [[ "$scenario" == late-source-write && -n "$namespace_created" ]]; then
        release_claim >/dev/null 2>&1 || true
    fi
    if [[ -n "$namespace_created" ]]; then k delete namespace "$ns" --wait=false --ignore-not-found || true; fi
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
key=$("$vm" key)
for node in lk2 lk3; do
    port=$(cat "$BENCH_WORK/vms/$node/port")
    [[ "$port" =~ ^[0-9]+$ ]]
    "$vm" ssh "$node" 'sudo install -d -m 0700 /root/.ssh &&
        sudo install -m 0600 /dev/null /root/.ssh/authorized_keys &&
        sudo tee /root/.ssh/authorized_keys >/dev/null' < "$key.pub"
    options=(-o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=no
             -o UserKnownHostsFile=/dev/null -o GlobalKnownHostsFile=/dev/null -o LogLevel=ERROR)
    actual=$(/usr/bin/ssh -F /dev/null -i "$key" "${options[@]}" -o ConnectTimeout=5 -p "$port" root@127.0.0.1 'id -u')
    [[ "$actual" == 0 ]]
    annotation=$(python3 - "$port" "$key" <<'PY'
import json
import sys
print(json.dumps({"dest": "root@127.0.0.1", "port": int(sys.argv[1]), "identityFile": sys.argv[2],
                  "options": ["IdentitiesOnly=yes", "StrictHostKeyChecking=no",
                              "UserKnownHostsFile=/dev/null", "GlobalKnownHostsFile=/dev/null", "LogLevel=ERROR"]}))
PY
)
    k annotate node "$node" "cluster.litek8s.dev/ssh=$annotation" --overwrite
done

k create namespace "$ns"
namespace_created=1
for ((i = 0; i < 45; i++)); do
    if k -n "$ns" get serviceaccount default >/dev/null 2>&1; then break; fi
    sleep 1
done
k -n "$ns" get serviceaccount default -o name
cordoned=1
k cordon lk1 lk3
k -n "$ns" create -f - <<'YAML'
apiVersion: v1
kind: PersistentVolumeClaim
metadata:
  name: data
spec:
  storageClassName: local-path
  accessModes: [ReadWriteOnce]
  resources:
    requests:
      storage: 16Mi
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: holder
spec:
  replicas: 1
  selector:
    matchLabels: {app: move-holder}
  template:
    metadata:
      labels: {app: move-holder}
    spec:
      terminationGracePeriodSeconds: 1
      volumes: [{name: data, persistentVolumeClaim: {claimName: data}}]
      containers:
      - name: holder
        image: busybox:1.36.1
        command: [sleep, "3600"]
        volumeMounts: [{name: data, mountPath: /data}]
YAML

ready_pod() {
    kubectl --kubeconfig "$KUBECONFIG" -n "$ns" rollout status deployment/holder --timeout=180s >&2
    k -n "$ns" get pods -l app=move-holder -o jsonpath='{.items[0].metadata.name}'
}
record_binding() {
    local side=$1
    k -n "$ns" get pvc data -o json > "$out/$side-pvc.json"
    k get pv "$pv" -o json > "$out/$side-pv.json"
}

patch_runtime() {
    local patch
    patch=$(python3 -c 'import json,sys; print(json.dumps({"status":{"nodeInfo":{"containerRuntimeVersion":sys.argv[1]}}}))' "$2")
    k patch node "$1" --subresource=status --type=merge -p "$patch"
}

release_claim() {
    k -n "$ns" patch pvc data --type=json -p "[
        {\"op\":\"test\",\"path\":\"/metadata/finalizers\",\"value\":[\"$hold_finalizer\"]},
        {\"op\":\"remove\",\"path\":\"/metadata/finalizers/0\"}]"
}

late_source_write() {
    kubectl --kubeconfig "$KUBECONFIG" -n "$ns" wait --for=jsonpath='{.metadata.deletionTimestamp}' pvc/data --timeout=120s
    # Model a writer that ran between the final Pod list and PVC drain.
    # Hold the old claim until its short-lived write is complete.
    "$vm" ssh lk2 "printf tampered | sudo dd of='$dir/sentinel' bs=1 conv=notrunc status=none"
    for ((i = 0; i < 30; i++)); do
        if release_claim; then return; fi
        sleep 1
    done
    return 1
}

host_checksum() {
    local result
    result=$("$checkout/bench/spec12-volume-hook.sh" checksum "$1" "$pv")
    printf '%s\n' "${result%% *}"
}

volume_metadata() {
    "$vm" ssh "$1" "sudo python3 - '$dir' '$2' '${3:-}'" <<'PY'
import errno
import os
from pathlib import Path
import struct
import sys

root, mode, container = sys.argv[1:]
root = Path(root)
if container:
    pid = (root.parent.parent / "containers" / container / "init.pid").read_text().strip()
    assert pid.isdecimal() and int(pid) > 0
    mount = Path(f"/proc/{pid}/root/data")
    assert os.path.samefile(root, mount)
    root = mount

def acl_entries(owner, named_user, group, other):
    # Linux POSIX ACL xattr version 2. An access ACL on sentinel leaves its mode
    # at 0644. A default ACL on the directory only affects inherited ACLs.
    entries = [(1, owner, -1), (2, named_user, 12345), (4, group, -1),
               (16, group, -1), (32, other, -1)]
    return struct.pack("<I", 2) + b"".join(struct.pack("<HHi", *e) for e in entries)

for path, name, value in (
    (root / "sentinel", "user.litek8s-move", b"metadata\x00value\n"),
    (root / "sentinel", "system.posix_acl_access", acl_entries(6, 4, 4, 4)),
    (root, "system.posix_acl_default", acl_entries(7, 5, 5, 5)),
):
    if mode == "seed":
        os.setxattr(path, name, value)
    if (mode, name) in {("missing-default", "system.posix_acl_default"),
                        ("missing-xattr", "user.litek8s-move")}:
        try:
            os.getxattr(path, name)
        except OSError as error:
            assert error.errno == errno.ENODATA
        else:
            raise AssertionError(f"{name} is still present")
        print(name, "absent")
    else:
        actual = os.getxattr(path, name)
        assert actual == value, (name, actual.hex(), value.hex())
        print(name, actual.hex())
PY
}

pod=$(ready_pod)
[[ "$(k -n "$ns" get pod "$pod" -o jsonpath='{.spec.nodeName}')" == lk2 ]]
k -n "$ns" exec "$pod" -- sh -ec 'umask 022; dd if=/dev/urandom of=/data/sentinel bs=1024 count=32; printf baseline | dd of=/data/sentinel bs=1 conv=notrunc; sync'
before=$(k -n "$ns" exec "$pod" -- sha256sum /data/sentinel)
[[ "$before" =~ ^[0-9a-f]{64}[[:space:]] ]]
pv=$(k -n "$ns" get pvc data -o jsonpath='{.spec.volumeName}')
[[ "$pv" =~ ^pvc-[a-z0-9-]+$ ]]
dir="/var/lib/spec12/node/crun/volumes/litek8s-pv-$pv"
volume_metadata lk2 seed > "$out/before-metadata"
record_binding before
k uncordon lk1 lk3
cordoned=
spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"
mkdir -p "$out/ssh" "$out/cli-home" "$out/tmp"
cat > "$out/ssh/ssh" <<'WRAPPER'
#!/usr/bin/env bash
set -euo pipefail
case "$MOVE_SCENARIO" in
    unsupported-*|wrong-target-hostname) echo 'move unexpectedly attempted SSH' >&2; exit 1 ;;
    changed-destination|dropped-copy-acl|changed-destination-xattr)
        port=
        args=("$@")
        for ((i = 0; i < ${#args[@]}; i++)); do
            if [[ "${args[i]}" == -p ]]; then port=${args[i+1]}; break; fi
        done
        last=${!#}
        mutation=
        if [[ "$port" == "$MOVE_TARGET_PORT" ]]; then
            case "$MOVE_SCENARIO:$last" in
                changed-destination:*'/init.pid'*)
                    mutation="printf tampered | dd of='$MOVE_VOLUME_DIR/sentinel' bs=1 conv=notrunc status=none"
                    ;;
                dropped-copy-acl:*sha256sum*)
                    mutation="python3 -c 'import os, sys; os.removexattr(*sys.argv[1:])' '$MOVE_VOLUME_DIR' system.posix_acl_default"
                    ;;
                changed-destination-xattr:*'/init.pid'*)
                    mutation="python3 -c 'import os, sys; os.removexattr(*sys.argv[1:])' '$MOVE_VOLUME_DIR/sentinel' user.litek8s-move"
                    ;;
            esac
        fi
        if [[ -n "$mutation" ]]; then
            unset 'args[${#args[@]}-1]'
            /usr/bin/ssh -F /dev/null "${args[@]}" "$mutation"
        fi
        ;;
esac
exec /usr/bin/ssh -F /dev/null "$@"
WRAPPER
chmod 700 "$out/ssh/ssh"
case "$scenario" in
    unsupported-source|unsupported-target)
        if [[ "$scenario" == unsupported-source ]]; then node=lk2; else node=lk3; fi
        saved_runtime=$(k get node "$node" -o jsonpath='{.status.nodeInfo.containerRuntimeVersion}')
        [[ "$saved_runtime" == crun://* ]]
        runtime_node=$node
        patch_runtime "$node" 'containerd://fixture'
        ;;
    wrong-target-hostname)
        [[ "$(k get node lk3 -o jsonpath='{.metadata.labels.kubernetes\.io/hostname}')" == lk3 ]]
        hostname_changed=1
        k label node lk3 kubernetes.io/hostname=wrong-hostname --overwrite
        ;;
    finished-holder)
        k -n "$ns" create -f - <<'YAML'
apiVersion: v1
kind: Pod
metadata: {name: finished-holder}
spec:
  nodeName: lk2
  restartPolicy: Never
  volumes: [{name: data, persistentVolumeClaim: {claimName: data, readOnly: true}}]
  containers:
  - name: reader
    image: busybox:1.36.1
    command: [test, -f, /data/sentinel]
    volumeMounts: [{name: data, mountPath: /data, readOnly: true}]
YAML
        k -n "$ns" wait --for=jsonpath='{.status.phase}'=Succeeded pod/finished-holder --timeout=90s
        ;;
    late-source-write)
        k -n "$ns" patch pvc data --type=json -p "[
            {\"op\":\"add\",\"path\":\"/metadata/finalizers/-\",\"value\":\"$hold_finalizer\"}]"
        late_source_write > "$out/writer.log" 2>&1 &
        writer=$!
        ;;
esac
move() {
    PATH="$out/ssh:$PATH" TMPDIR="$out/tmp" LITEK8S_HOME="$out/cli-home" \
        MOVE_SCENARIO="$scenario" MOVE_TARGET_PORT="$(cat "$BENCH_WORK/vms/lk3/port")" MOVE_VOLUME_DIR="$dir" \
        "$cli" volume move "$ns/data" --to lk3 --scale --node-dir /var/lib/spec12/node --yes --delete-source 2>&1 |
        tee "$out/move.log"
}

if [[ "$scenario" != success ]]; then
    if move; then echo "move unexpectedly succeeded ($scenario)" >&2; exit 1; fi
    case "$scenario" in
        unsupported-*|wrong-target-hostname|finished-holder|dropped-copy-acl)
            case "$scenario" in
                finished-holder)
                    grep -F "finished Pods still hold $ns/data: finished-holder" "$out/move.log"
                    [[ "$(k -n "$ns" get pod finished-holder -o jsonpath='{.status.phase}')" == Succeeded ]]
                    ;;
                unsupported-*) grep -F "node $runtime_node reports runtime \"containerd://fixture\"" "$out/move.log" ;;
                wrong-target-hostname) grep -F 'node lk3 has kubernetes.io/hostname "wrong-hostname"' "$out/move.log" ;;
                dropped-copy-acl) grep -F 'destination copy checksum mismatch' "$out/move.log" ;;
            esac
            record_binding after
            for kind in pv pvc; do
                python3 -c 'import json,sys; assert len({json.load(open(p))["metadata"]["uid"] for p in sys.argv[1:]}) == 1' \
                    "$out/before-$kind.json" "$out/after-$kind.json"
            done
            [[ "$(host_checksum lk2)" == "${before%% *}" ]]
            volume_metadata lk2 verify > "$out/source-metadata"
            cmp "$out/before-metadata" "$out/source-metadata"
            if [[ "$scenario" == dropped-copy-acl ]]; then
                resumed=$(ready_pod)
                [[ "$(k -n "$ns" get pod "$resumed" -o jsonpath='{.spec.nodeName}')" == lk2 ]]
                [[ "$(host_checksum lk3)" == "${before%% *}" ]]
                volume_metadata lk3 missing-default > "$out/target-metadata"
            else
                [[ "$(ready_pod)" == "$pod" ]]
                "$checkout/bench/spec12-volume-hook.sh" absent lk3 "$pv"
            fi
            ;;
        late-source-write)
            wait "$writer"
            writer=
            grep -F 'retained source after claim drain checksum mismatch' "$out/move.log"
            [[ -z "$(k -n "$ns" get pvc data --ignore-not-found -o name)" ]]
            [[ "$(k get pv "$pv" -o jsonpath='{.spec.persistentVolumeReclaimPolicy}')" == Retain ]]
            [[ "$(host_checksum lk2)" != "${before%% *}" ]]
            [[ "$(host_checksum lk3)" == "${before%% *}" ]]
            ;;
        changed-destination|changed-destination-xattr)
            grep -F 'replacement mount checksum mismatch' "$out/move.log"
            record_binding after
            [[ "$(k -n "$ns" get pvc data -o jsonpath='{.status.phase}')" == Bound ]]
            [[ "$(host_checksum lk2)" == "${before%% *}" ]]
            if [[ "$scenario" == changed-destination-xattr ]]; then
                [[ "$(host_checksum lk3)" == "${before%% *}" ]]
                volume_metadata lk2 verify > "$out/source-metadata"
                cmp "$out/before-metadata" "$out/source-metadata"
                volume_metadata lk3 missing-xattr > "$out/target-metadata"
            else
                [[ "$(host_checksum lk3)" != "${before%% *}" ]]
            fi
            ;;
    esac
    if [[ "$scenario" == late-source-write || "$scenario" == changed-destination* ]]; then
        [[ "$(k -n "$ns" get deployment holder -o jsonpath='{.spec.replicas}')" == 0 ]]
        [[ -z "$(k -n "$ns" get pods -o name)" ]]
        compgen -G "$out/tmp/litek8s-volume-move-*.json"
    fi
    printf 'PASS %s\n' "$scenario"
    exit 0
fi

move
grep -F 'mounted SHA-256' "$out/move.log"

pod=$(ready_pod)
[[ "$(k -n "$ns" get pod "$pod" -o jsonpath='{.spec.nodeName}')" == lk3 ]]
after=$(k -n "$ns" exec "$pod" -- sha256sum /data/sentinel)
[[ "$before" == "$after" ]]
container=$(k -n "$ns" get pod "$pod" -o jsonpath='{.status.containerStatuses[0].containerID}')
[[ "$container" =~ ^crun://[0-9a-f]{32}$ ]]
volume_metadata lk3 verify "${container#crun://}" > "$out/target-metadata"
cmp "$out/before-metadata" "$out/target-metadata"
"$checkout/bench/spec12-volume-hook.sh" absent lk2 "$pv"
record_binding after
python3 - "$out" <<'PY'
import json
from pathlib import Path
import sys

def read(name):
    return json.loads((out / (name + ".json")).read_text())

out = Path(sys.argv[1])
old_pv, new_pv = read("before-pv"), read("after-pv")
old_pvc, new_pvc = read("before-pvc"), read("after-pvc")
for old, new in ((old_pv, new_pv), (old_pvc, new_pvc)):
    assert old["metadata"]["uid"] != new["metadata"]["uid"]
    assert new["status"]["phase"] == "Bound"
pv_uid = new_pv["metadata"]["uid"]
assert old_pvc["metadata"]["annotations"]["storage.litek8s.dev/bound-volume-uid"] == old_pv["metadata"]["uid"]
assert new_pvc["metadata"]["annotations"]["storage.litek8s.dev/bound-volume-uid"] == pv_uid
assert new_pv["spec"]["claimRef"]["uid"] == new_pvc["metadata"]["uid"]
assert new_pvc["spec"]["volumeName"] == new_pv["metadata"]["name"]
assert new_pv["spec"]["nodeAffinity"]["required"]["nodeSelectorTerms"][0]["matchExpressions"][0]["values"] == ["lk3"]
PY
printf '%s\n' "$after" > "$out/verified-checksum"
printf 'PASS %s\n' "$scenario"
