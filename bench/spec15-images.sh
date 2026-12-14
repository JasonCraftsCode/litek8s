# shellcheck shell=bash
# Sourced by spec15-dedicated.sh. Run after the first two guests have been
# removed, with the process control Pod still running.
# shellcheck disable=SC2154
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
    echo 'Run this case through bench/spec15-dedicated.sh on the disposable KVM node.' >&2
    exit 2
fi

(
    set -euo pipefail
    umask 077
    registry_dir=$work/registry
    mkdir "$registry_dir"
    registry_pid=''
    trap 'stop_job "$registry_pid"; rm -f "$registry_dir/config.json" "$registry_dir/busybox.tar"' EXIT
    # Reuse the warmed control image, including any dynamic loader. Exclude
    # projected files, writable data directories and pseudo-filesystems.
    # shellcheck disable=SC2016 # Expand in the control container.
    p exec --request-timeout=60s process -c app -- sh -ec '
        cd /
        set -- bin
        for d in lib lib64 usr/lib; do
            if [ -d "$d" ]; then set -- "$@" "$d"; fi
        done
        exec tar cf - "$@"
    ' > "$registry_dir/busybox.tar"
    python3 "$harness_dir/spec15-registry.py" "$registry_dir" > "$registry_dir/requests" &
    registry_pid=$!
    deadline=$((SECONDS + 30))
    until [[ -s $registry_dir/reference ]]; do
        if ! kill -0 "$registry_pid" || (( SECONDS >= deadline )); then fail 'local registry failed to start'; fi
        sleep 0.2
    done
    read -r reference manifest < "$registry_dir/reference"
    p create secret generic registry-pull --type=kubernetes.io/dockerconfigjson \
        --from-file=".dockerconfigjson=$registry_dir/config.json"
    rm "$registry_dir/config.json"

    image_pod() {
        local name=$1 policy=$2 secret=$3
        jq -n --arg name "$name" --arg policy "$policy" --arg image "$reference" --arg secret "$secret" '
            {apiVersion:"v1", kind:"Pod", metadata:{name:$name}, spec:{
                runtimeClassName:"microvm", terminationGracePeriodSeconds:2, automountServiceAccountToken:false,
                imagePullSecrets:(if $secret == "" then [] else [{name:$secret}] end),
                containers:[{name:"app", image:$image, imagePullPolicy:$policy, command:["/bin/busybox","sleep","900"],
                    resources:{requests:{cpu:"40m",memory:"4Mi"},limits:{cpu:"400m",memory:"32Mi"}}}]
            }}' | p create -f -
    }
    image_pod pull-denied Always ''
    deadline=$((SECONDS + 180))
    until pod_json pull-denied > "$registry_dir/denied.json" && jq -e '
        any(.status.containerStatuses[]?; (.containerID // "") == "" and
        (.state.waiting.message // "" | contains("requires authentication")))' "$registry_dir/denied.json" >/dev/null; do
        (( SECONDS < deadline )) || fail 'unauthenticated pull did not receive an authentication error'
        sleep 1
    done
    grep -Fxq challenge "$registry_dir/requests" || fail 'missing registry challenge'
    p delete pod pull-denied --request-timeout=95s --timeout=90s

    for policy in Always Never; do
        pod=private-${policy,,}
        target="$registry_dir/$pod"
        if [[ $policy == Always ]]; then
            image_pod "$pod" Always registry-pull
        else
            # No registry and no Secret. Only the node's own image store can
            # supply a fresh guest, which must see a pristine writable layer.
            stop_job "$registry_pid"
            registry_pid=''
            p delete secret registry-pull
            image_pod "$pod" Never ''
        fi
        p wait --for=condition=Ready "pod/$pod" --request-timeout=245s --timeout=240s
        capture_vm "$pod" "$target"
        jq -e --arg digest "$manifest" 'any(.status.containerStatuses[]?;
            .name == "app" and (.imageID | endswith($digest)))' "$target.pod" >/dev/null
        # shellcheck disable=SC2016 # Expand in the microVM container.
        p exec "$pod" -c app -- sh -ec '
            test ! -e /fixture/deleted
            test ! -e /fixture/opaque/old
            test -f /fixture/opaque/new
            test "$(/bin/busybox stat -c %u:%g:%a /fixture/owned)" = 1234:2345:640
            test "$(cat /fixture/owned)" = original
            echo copied > /fixture/owned
        '
        id=$(jq -er .id "$target")
        attempt=$(app_instance < "$target.pod")
        attempt=${attempt#"microvm://vm-$id."}
        [[ $attempt =~ ^[0-9a-f]{32}$ ]] || fail 'invalid private image attempt'
        # Check copy-up through the exact export, including the user xattr
        # that BusyBox variants without getfattr cannot inspect directly.
        python3 - "/run/litek8s/microvm/$id/staging/$id/$attempt/rootfs/fixture/owned" <<'PY'
import os
from pathlib import Path
import sys
path = Path(sys.argv[1])
if path.read_bytes() != b"copied\n" or os.getxattr(path, "user.spec15") != b"retained":
    raise SystemExit("guest copy-up lost data or the layer xattr")
PY
        p delete pod "$pod" --request-timeout=95s --timeout=90s
        assert_removed "$id" "$(jq -er .ip "$target")"
    done
    grep -Fxq 'authorized application/vnd.oci.image.manifest.v1+json' "$registry_dir/requests"
    jq -es '.[0].boot != .[1].boot' "$registry_dir/private-always" "$registry_dir/private-never" >/dev/null
    check authenticated-image-pull-whiteouts-and-cache
)
