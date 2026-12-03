#!/usr/bin/env bash
# Live upgrade check for the bundled Spec 13 release candidate.
set -euo pipefail
umask 077
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=SCRIPTDIR/spec12-vm-state.sh
source "$here/spec12-vm-state.sh"

baseline_revision=5e3332fc440edd86df1f4e0ffa89d8fee2098add
baseline_version=v1.33.0+litek8s
shipping_version=v1.37.3+litek8s
client_version=v1.33.13
ns=spec13-upgrade
record=upgraderecords.upgrade.spec13.litek8s.test
record_api=/apis/upgrade.spec13.litek8s.test/v1/namespaces/$ns/upgraderecords
nodes=(lk1 lk2 lk3)
worker=lk2
guest=/var/lib/spec12
unit=spec12-kube
stage=/tmp/spec13-candidate
vm="$here/vm.sh"
cluster="$here/spec12-cluster.sh"

fail() { echo "spec13 upgrade: $*" >&2; exit 1; }
expect() { [[ "$1" == "$2" ]] || fail "$3 (expected '$2', got '$1')"; }
is_sha256() { [[ "$1" =~ ^[a-f0-9]{64}$ ]]; }
digest() { shasum -a 256 <"$1" | awk '{print $1}'; }
bounded() { "$timeout_bin" --kill-after=10s "$@"; }
k() { bounded 20s kubectl --kubeconfig "$KUBECONFIG" --cache-dir "$work/discovery" --request-timeout=12s -n "$ns" "$@"; }
wait_k() { bounded 200s kubectl --kubeconfig "$KUBECONFIG" --cache-dir "$work/discovery" -n "$ns" "$@" --timeout=180s; }
r() { bounded 35s "$vm" ssh "$@"; }
retry() {
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS < deadline)) || return 1
        sleep 2
    done
}

owned_vm() {
    local node=$1 mode=${2:-running} dir="$work/vms/$1" attached="BENCH_HOST_$1" pid process
    [[ -z "${!attached:-}" && -d "$dir" && ! -L "$dir" && ! -e "$dir/target" && ! -L "$dir/target" ]] || return 1
    if [[ "$mode" == teardown && ! -e "$dir/qemu.pid" && ! -L "$dir/qemu.pid" ]]; then return 0; fi
    [[ -f "$dir/disk.qcow2" && ! -L "$dir/disk.qcow2" && -f "$dir/port" && ! -L "$dir/port" &&
       -f "$dir/qemu.pid" && ! -L "$dir/qemu.pid" ]] || return 1
    [[ "$(cat "$dir/port")" == "$((SPEC12_SSH_BASE + ${node#lk}))" ]] || return 1
    read -r pid <"$dir/qemu.pid" || return 1
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
    if ! process=$(ps -ww -p "$pid" -o command=); then [[ "$mode" == teardown ]]; return; fi
    [[ "$process" == *qemu-system-* && "$process" == *"file=$dir/disk.qcow2"* &&
       "$process" == *"-pidfile $dir/qemu.pid"* ]]
}

owned_cluster() {
    spec12_owns "$work" bundled && [[ -s "$KUBECONFIG" && ! -L "$KUBECONFIG" &&
        -s "$work/spec12-cluster.uid" && ! -L "$work/spec12-cluster.uid" ]] || return 1
    local node
    for node in "${nodes[@]}"; do owned_vm "$node" || return 1; done
    # shellcheck disable=SC2016
    bounded 10s bash -c 'source "$1"; spec12_check_uid "$2" "$3"' _ \
        "$here/spec12-vm-state.sh" "$work" "$KUBECONFIG"
}

teardown() {
    local node dir
    for node in "${nodes[@]}"; do
        dir="$work/vms/$node"
        if [[ -e "$dir" || -L "$dir" ]]; then
            owned_vm "$node" teardown || { echo "Unowned VM state at $dir" >&2; return 1; }
        fi
    done
    bounded 50s "$cluster" down
}

cleanup() {
    local result=$? cleanup_result=0
    trap - EXIT
    trap '' INT TERM
    # This scratch directory was created by this invocation. The shared fixture
    # records partial startup ownership before booting the first guest.
    if spec12_owns "$work" bundled; then
        teardown >"$out/teardown.log" 2>&1 || cleanup_result=$?
    fi
    if [[ -e "$work/spec12-profile" || -e "$work/spec12-tunnel-dir" ]] || compgen -G "$work/vms/*" >/dev/null ||
        compgen -G "$work/lanhub-*.pid" >/dev/null; then
        cleanup_result=1
    fi
    if ((cleanup_result == 0)); then
        rm -rf -- "$work" || cleanup_result=$?
    fi
    if ((cleanup_result != 0)); then echo "Fixture teardown incomplete. Scratch directory retained at $work" >&2; fi
    printf 'phase=%s\ncheck_exit=%s\nteardown_exit=%s\n' "$phase" "$result" "$cleanup_result" >"$out/result.txt"
    ((result == 0)) || exit "$result"
    ((cleanup_result == 0)) || exit "$cleanup_result"
    echo "PASS Spec 13 live upgrade checks. Evidence in $out"
}

api_ready() { k get --raw=/readyz >/dev/null 2>&1; }

# Record the guest's current systemd MainPID, installed binary, and live executable.
inspect_node() {
    local node=$1 hash=$2 dir=$3 pid installed running observation
    observation=$(r "$node" "set -eu
        pid=\$(systemctl show '$unit' -p MainPID --value)
        test \"\$pid\" -gt 0
        printf '%s\n' \"\$pid\"
        sudo -n sha256sum -- '$guest/kube' \"/proc/\$pid/exe\"")
    printf '%s\n' "$observation" >"$dir/$node-process.txt"
    { read -r pid; read -r installed _; read -r running _; } <<<"$observation"
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || fail "missing MainPID on $node"
    expect "$installed" "$hash" "installed binary on $node"
    expect "$running" "$hash" "live executable on $node"
}

restart_node() {
    local node=$1 dir=$2 previous=$3 old_pid new_pid
    owned_cluster || fail "lost fixture ownership before restarting $node"
    if [[ "$node" == lk1 ]]; then
        bounded 60s "$cluster" server
        retry 60 api_ready || fail "API failed to recover after server restart"
    else
        bounded 60s "$cluster" agent "$node"
    fi
    inspect_node "$node" "$candidate_hash" "$dir"
    read -r old_pid <"$previous/$node-process.txt"
    read -r new_pid <"$dir/$node-process.txt"
    [[ "$old_pid" != "$new_pid" ]] || fail "systemd MainPID did not change on $node"
}

node_profile() {
    jq -e --arg version "$1" --arg arch "$2" '
        ([.items[].metadata.name] | sort) == ["lk1", "lk2", "lk3"] and
        all(.items[];
            .status.nodeInfo.kubeletVersion == $version and
            .status.nodeInfo.operatingSystem == "linux" and
            .status.nodeInfo.architecture == $arch and
            (.status.nodeInfo.containerRuntimeVersion | startswith("crun://")) and
            ((.metadata.annotations["litek8s.dev/pod-network-profile"] // "builtin/builtin") == "builtin/builtin") and
            any(.status.conditions[]; .type == "Ready" and .status == "True"))' "$3" >/dev/null
}

version_profile() {
    jq -e --arg version "$1" --arg minor "$2" '
        .gitVersion == $version and .major == "1" and .minor == $minor' "$3" >/dev/null
}

read_profile() {
    local dir=$1 version=$2 minor=$3
    k get --raw=/version >"$dir/version.json"
    version_profile "$version" "$minor" "$dir/version.json" || fail "unexpected server metadata in $dir/version.json"
    retry 75 read_nodes "$dir" "$version" || fail "unexpected Node readiness or metadata in $dir/nodes.json"
    k get --raw=/litek8s/v1/integrations >"$dir/integrations.json"
    jq -e '.storageBackend == "wal" and .storageReady == true and .enableCsi == false and
        .localProvisioner == "enabled" and .podNetwork == "builtin" and .policyProvider == "builtin"' \
        "$dir/integrations.json" >/dev/null || fail "expected bundled WAL, networking, policy, and local storage"
}

read_nodes() {
    k get nodes -o json >"$1/nodes.json" && node_profile "$2" "$BENCH_VM_ARCH" "$1/nodes.json"
}

legacy_pod() {
    jq -e '[.status, .status.conditions[]?, .status.containerStatuses[]?] | all(.[];
        (has("observedGeneration") or has("resize") or has("allocatedResources") or
         has("allocatedResourcesStatus") or has("resources")) | not) and
        (.[0].conditions | all(.type != "PodResizePending" and .type != "PodResizeInProgress"))' "$1" >/dev/null
}

pod_identity() {
    jq -Se --arg node "$worker" '
        select(.status.phase == "Running" and .spec.nodeName == $node and
            any(.status.conditions[]; .type == "Ready" and .status == "True")) |
        {uid: .metadata.uid, node: .spec.nodeName} +
            (.status.containerStatuses[] | select(.name == "app" and .ready == true) |
             {containerID, restartCount, startedAt: .state.running.startedAt}) |
        select((.uid | length > 0) and (.containerID | length > 0) and
            (.startedAt | length > 0) and .restartCount == 0)' "$1"
}

volume_identity() {
    jq -Sne --slurpfile claim "$1" --slurpfile volume "$2" '
        $claim[0] as $c | $volume[0] as $v |
        select($c.status.phase == "Bound" and $v.status.phase == "Bound" and
            $c.spec.storageClassName == "local-path" and $v.spec.storageClassName == "local-path" and
            $v.metadata.annotations["pv.kubernetes.io/provisioned-by"] == "litek8s.dev/local-path" and
            $v.spec.claimRef.uid == $c.metadata.uid and $v.spec.claimRef.name == $c.metadata.name and
            $v.spec.claimRef.namespace == $c.metadata.namespace and $v.metadata.name == $c.spec.volumeName and
            ($v.spec.local.path | startswith("/")) and
            ($c.metadata.uid | length > 0) and ($v.metadata.uid | length > 0)) |
        {claimUID: $c.metadata.uid, volumeUID: $v.metadata.uid, volumeName: $v.metadata.name,
         localPath: $v.spec.local.path, nodeAffinity: $v.spec.nodeAffinity}'
}

same_file() {
    diff -u "$1" "$2" || fail "$3"
}

read_persisted() {
    local dir=$1 pv
    k get crd "$record" -o json >"$dir/crd.json"
    k get --raw "$record_api/saved" >"$dir/record.json"
    k get configmap stored -o json >"$dir/configmap.json"
    k get deployment app -o json >"$dir/deployment.json"
    k get pvc data -o json >"$dir/claim.json"
    pv=$(jq -er '.spec.volumeName | strings | select(length > 0)' "$dir/claim.json")
    k get pv "$pv" -o json >"$dir/volume.json"
    volume_identity "$dir/claim.json" "$dir/volume.json" >"$dir/volume-identity.json" || fail "invalid local PVC/PV binding"
    jq -Se '{uid: .metadata.uid, spec: .spec}' "$dir/crd.json" >"$dir/crd-identity.json"
    jq -Se 'select(.spec == {message: "persisted custom object", replicas: 2}) |
        {uid: .metadata.uid, spec: .spec}' "$dir/record.json" >"$dir/record-identity.json"
    jq -Se 'select(.data.message == "persisted config") | {uid: .metadata.uid, data}' \
        "$dir/configmap.json" >"$dir/configmap-identity.json"
    jq -Se 'select(.spec.replicas == 1 and .status.readyReplicas == 1) |
        {uid: .metadata.uid, replicas: .spec.replicas, selector: .spec.selector}' \
        "$dir/deployment.json" >"$dir/deployment-identity.json"
    local object
    for object in crd record configmap deployment; do
        jq -e '.uid | length > 0' "$dir/$object-identity.json" >/dev/null
    done
}

require_crd_validation() {
    local dir=$1
    if k create --raw "$record_api" -f - >"$dir/invalid-record.txt" 2>&1 <<'JSON'
{"apiVersion":"upgrade.spec13.litek8s.test/v1","kind":"UpgradeRecord","metadata":{"name":"invalid"},"spec":{"message":"bad value","replicas":5}}
JSON
    then
        fail "CRD accepted a value outside the schema's replica limit"
    fi
    if ! grep -Eq '^The .+ is invalid:|^Error from server \(Invalid\):' "$dir/invalid-record.txt" ||
        ! grep -Fq 'spec.replicas:' "$dir/invalid-record.txt"; then
        cat "$dir/invalid-record.txt" >&2
        fail "CRD did not reject the invalid replica field"
    fi
}

single_pod() {
    k get pods -l app=spec13-upgrade -o json | jq -er '
        [.items[] | select(.metadata.deletionTimestamp == null)] |
        select(length == 1) | .[0].metadata.name'
}

probe_pod() {
    # shellcheck disable=SC2016
    k exec "$1" -c app -- sh -ec '
        awk "{print \$22}" /proc/1/stat
        sha256sum /data/sentinel
        printf "%s\n" "$UPGRADE_MESSAGE"'
}

read_pod() {
    local dir=$1 pod=$2
    retry 75 probe_pod "$pod" >"$dir/probe.txt" || fail "could not exec into $pod"
    k get pod "$pod" -o json >"$dir/pod.json"
    pod_identity "$dir/pod.json" >"$dir/pod-identity.json" || fail "invalid running Pod or container identity"
    sed -n '2p' "$dir/probe.txt" >"$dir/checksum.txt"
    expect "$(cat "$dir/checksum.txt")" "$sentinel_hash  /data/sentinel" "PVC sentinel checksum in $pod"
    expect "$(sed -n '3p' "$dir/probe.txt")" 'persisted config' "config value in $pod"
    [[ "$(sed -n '1p' "$dir/probe.txt")" =~ ^[0-9]+$ ]] || fail "missing Pod process start time"
}

check_persisted() {
    local dir=$1 object
    owned_cluster || fail "fixture identity changed"
    read_profile "$dir" "$shipping_version" 37
    require_crd_validation "$dir"
    read_persisted "$dir"
    for object in crd record configmap deployment volume; do
        same_file "$before/$object-identity.json" "$dir/$object-identity.json" "$object changed after upgrade"
    done
}

check_original_pod() {
    local dir=$1 pod=$2
    read_pod "$dir" "$pod"
    jq -e '.metadata.annotations["upgrade.spec13.litek8s.test/verified"] == "true"' "$dir/pod.json" >/dev/null ||
        fail "original Pod did not retain the annotation written by the upgraded API"
    same_file "$before/pod-identity.json" "$dir/pod-identity.json" "original Pod or container identity changed"
    same_file "$before/probe.txt" "$dir/probe.txt" "original Pod process or data changed"
}

main() {
    if [[ $# != 6 ]]; then
        echo "Usage: $0 BASE_LINUX_BIN BASE_SHA256 CANDIDATE_LINUX_BIN CANDIDATE_SHA256 CANDIDATE_REV OUTPUT_DIR" >&2
        exit 2
    fi
    local starting=$1 starting_hash=$2 candidate=$3 candidate_rev=$5 node base_cli candidate_cli port image_hash
    local release_cli='^litek8s [0-9]+\.[0-9]+\.[0-9]+[^[:space:]]* \(LITEK8S_HOME=/var/lib/spec12/home\)$'
    candidate_hash=$4
    out=$6
    [[ -f "$starting" && -x "$starting" && -f "$candidate" && -x "$candidate" ]] || fail "need two executable Linux binaries"
    is_sha256 "$starting_hash" && is_sha256 "$candidate_hash" && [[ "$starting_hash" != "$candidate_hash" ]] ||
        fail "supply two distinct lowercase SHA-256 digests"
    [[ "$candidate_rev" =~ ^[a-f0-9]{40}$ && "$candidate_rev" != "$baseline_revision" ]] || fail "supply the candidate's full, distinct Git revision"
    expect "$(digest "$starting")" "$starting_hash" "baseline binary SHA-256"
    expect "$(digest "$candidate")" "$candidate_hash" "candidate binary SHA-256"
    for node in "${nodes[@]}"; do
        local attached="BENCH_HOST_$node"
        [[ -z "${!attached:-}" ]] || fail "external VM attachment ($attached) is unsupported"
    done
    unset SPEC12_BUNDLED_OPTIONS SPEC12_BUNDLED_AGENT_OPTIONS SPEC12_ENABLE_DRA
    export BENCH_VM_ARCH=${BENCH_VM_ARCH:-$([[ "$(uname -m)" == x86_64 ]] && echo amd64 || echo arm64)}
    [[ "$BENCH_VM_ARCH" == amd64 || "$BENCH_VM_ARCH" == arm64 ]] || fail "BENCH_VM_ARCH must be amd64 or arm64"
    [[ -z "${BENCH_IMAGE_SHA256:-}" ]] || is_sha256 "$BENCH_IMAGE_SHA256" || fail "invalid BENCH_IMAGE_SHA256"
    local pinned_image=${SPEC13_UPGRADE_VM_IMAGE:-}
    if [[ -n "$pinned_image" ]]; then
        [[ "$pinned_image" == /* && -f "$pinned_image" && -n "${BENCH_IMAGE_SHA256:-}" ]] ||
            fail "SPEC13_UPGRADE_VM_IMAGE requires an absolute file path and BENCH_IMAGE_SHA256"
        expect "$(digest "$pinned_image")" "$BENCH_IMAGE_SHA256" "pinned VM image SHA-256"
    fi
    export SPEC12_API_PORT=${SPEC12_API_PORT:-27453} SPEC12_SSH_BASE=${SPEC12_SSH_BASE:-3450} BENCH_LAN_PORT=${BENCH_LAN_PORT:-48860}
    for port in "$SPEC12_API_PORT" "$SPEC12_SSH_BASE" "$BENCH_LAN_PORT"; do
        if [[ ! "$port" =~ ^[1-9][0-9]{3,4}$ ]] || ((port < 1024 || port > 65450)); then fail "invalid fixture port $port"; fi
    done
    timeout_bin=$(command -v timeout || command -v gtimeout) || fail "need GNU timeout"
    mkdir -- "$out" || fail "OUTPUT_DIR must be new"
    out=$(cd -- "$out" >/dev/null && pwd -P)
    bounded 15s kubectl version --client -o json >"$out/kubectl.json"
    expect "$(jq -er '.clientVersion.gitVersion' "$out/kubectl.json")" "$client_version" "kubectl version"
    work=$(mktemp -d /tmp/spec13-upgrade.XXXXXX)
    export BENCH_WORK="$work" KUBECONFIG="$work/spec12.kubeconfig" LITEK8S_BIN="$work/baseline"
    phase=startup
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    if [[ -n "$pinned_image" ]]; then
        mkdir -p "$work/images"
        ln -s "$pinned_image" "$work/images/ubuntu-24.04-server-cloudimg-$BENCH_VM_ARCH.img"
    fi
    install -m 0700 -- "$starting" "$LITEK8S_BIN"
    install -m 0700 -- "$candidate" "$work/candidate"
    expect "$(digest "$LITEK8S_BIN")" "$starting_hash" "staged baseline SHA-256"
    expect "$(digest "$work/candidate")" "$candidate_hash" "staged candidate SHA-256"
    printf 'baseline_revision=%s\nbaseline_sha256=%s\ncandidate_revision=%s\ncandidate_sha256=%s\narch=%s\n' \
        "$baseline_revision" "$starting_hash" "$candidate_rev" "$candidate_hash" "$BENCH_VM_ARCH" >"$out/artifacts.txt"
    before="$out/baseline"
    local upgraded="$out/upgraded" restarted="$out/restarted" replaced="$out/replaced"
    mkdir -- "$before" "$upgraded" "$restarted" "$replaced"

    echo "Starting the disposable baseline cluster"
    if ! bounded 1800s "$cluster" up >"$out/startup.log" 2>&1; then
        tail -n 30 "$out/startup.log" >&2
        fail "baseline cluster startup failed"
    fi
    owned_cluster || fail "need the kube-system UID and three owned bundled VMs"
    cat "$work/spec12-cluster.uid" >"$out/cluster-uid.txt"
    cat "$work/vms/lk1/shape" >"$out/vm-shape.txt"
    image_hash=$(digest "$work/images/ubuntu-24.04-server-cloudimg-$BENCH_VM_ARCH.img")
    is_sha256 "$image_hash" || fail "unable to record the VM base image SHA-256"
    printf '%s\n' "$image_hash" >"$out/guest-image-sha256.txt"
    read_profile "$before" "$baseline_version" 33
    for node in "${nodes[@]}"; do inspect_node "$node" "$starting_hash" "$before"; done
    base_cli=$(r lk1 "sudo -n env LITEK8S_HOME='$guest/home' '$guest/kube' --version")
    expect "$base_cli" "litek8s 0.2.26 (LITEK8S_HOME=$guest/home)" "baseline CLI release version"
    echo "$base_cli" >"$before/cli.txt"

    phase=seed
    k create namespace "$ns"
    k create -f "$here/spec13-upgrade-crd.yaml"
    wait_k wait --for=condition=Established "crd/$record"
    k create -f "$here/spec13-upgrade-workload.yaml"
    wait_k rollout status deployment/app
    local pod new_pod
    pod=$(single_pod)
    # shellcheck disable=SC2016
    k exec "$pod" -c app -- sh -ec 'printf "%s\n" "$1" > /data/sentinel; sync' sh "spec13-upgrade-$starting_hash"
    sentinel_hash=$(printf '%s\n' "spec13-upgrade-$starting_hash" | shasum -a 256 | awk '{print $1}')
    require_crd_validation "$before"
    read_persisted "$before"
    read_pod "$before" "$pod"
    legacy_pod "$before/pod.json" || fail "baseline Pod already has v1.37 generation or resize status"

    phase=upgrade
    echo "Upgrading the server, then both workers"
    owned_cluster || fail "lost fixture ownership before staging the candidate"
    for node in "${nodes[@]}"; do
        bounded 120s "$vm" scp "$node" "$work/candidate" "$stage"
        expect "$(r "$node" "sha256sum -- '$stage'" | awk '{print $1}')" "$candidate_hash" "staged binary on $node"
        candidate_cli=$(r "$node" "chmod 0700 '$stage' && LITEK8S_HOME='$guest/home' '$stage' --version")
        [[ "$candidate_cli" =~ $release_cli ]] ||
            fail "need a shipping release build on $node (got '$candidate_cli')"
        echo "$candidate_cli" >"$upgraded/$node-cli.txt"
    done
    for node in "${nodes[@]}"; do
        owned_cluster || fail "lost fixture ownership before installing on $node"
        r "$node" "sudo -n install -m 0755 -- '$stage' '$guest/kube.next' && sudo -n mv -f -- '$guest/kube.next' '$guest/kube'"
        restart_node "$node" "$upgraded" "$before"
        if [[ "$node" == lk1 ]]; then
            # Update the original Pod through the new API while its agent still runs the baseline.
            k annotate "pod/$pod" upgrade.spec13.litek8s.test/verified=true >"$upgraded/pod-write.txt"
        fi
    done
    check_persisted "$upgraded"
    check_original_pod "$upgraded" "$pod"

    phase=restart
    echo "Restarting the upgraded server and workers again"
    for node in "${nodes[@]}"; do restart_node "$node" "$restarted" "$upgraded"; done
    check_persisted "$restarted"
    check_original_pod "$restarted" "$pod"

    phase=replacement
    echo "Deleting the original Pod and checking its replacement"
    owned_cluster || fail "lost fixture ownership before replacing the Pod"
    wait_k delete "pod/$pod"
    wait_k rollout status deployment/app
    new_pod=$(retry 60 single_pod)
    [[ "$new_pod" != "$pod" ]] || fail "Deployment did not create a replacement Pod"
    wait_k wait --for=condition=Ready "pod/$new_pod"
    check_persisted "$replaced"
    read_pod "$replaced" "$new_pod"
    jq -e --slurpfile old "$before/pod-identity.json" '
        .uid != $old[0].uid and .containerID != $old[0].containerID' "$replaced/pod-identity.json" >/dev/null ||
        fail "replacement reused the original Pod or container identity"
    phase=passed
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then main "$@"; fi
