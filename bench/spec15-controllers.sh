# shellcheck shell=bash
# Sourced by spec15-dedicated.sh inside the disposable fixture.
# shellcheck disable=SC2154
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
    printf 'Run spec15-dedicated.sh to start the isolated controller fixture.\n' >&2
    exit 2
fi

controller_manifest() {
    jq -n --arg kind "$1" --arg name "$2" --arg image "$image" '
        {app: $name} as $labels |
        ($kind == "Job") as $job |
        {apiVersion: (if $job then "batch/v1" else "apps/v1" end),
         kind: $kind, metadata: {name: $name},
         spec: ((if $job then {backoffLimit: 0, completions: 1}
                 else {selector: {matchLabels: $labels}} end)
                + (if $kind == "StatefulSet" then {serviceName: $name, replicas: 1}
                   elif $kind == "Deployment" then {replicas: 1}
                   else {} end)
                + {template: {
                     metadata: {labels: $labels},
                     spec: {
                       runtimeClassName: "microvm", automountServiceAccountToken: false,
                       terminationGracePeriodSeconds: 2,
                       restartPolicy: (if $job then "Never" else "Always" end),
                       containers: [{
                         name: "app", image: $image, imagePullPolicy: "IfNotPresent",
                         command: ["sh", "-ec", "until test -f /tmp/complete; do sleep 1; done"],
                         resources: {requests: {cpu: "40m", memory: "4Mi"}, limits: {cpu: "400m", memory: "32Mi"}}
                       }]
                     }
                }})}'
}

controller_member() {
    local kind=$1 name=$2 target=$3 previous=${4:-} deadline pod parent uid
    deadline=$((SECONDS + 240))
    until p get pods -l "app=$name" -o json > "$target.list" &&
        pod=$(jq -er --arg previous "$previous" '
            .items | select(length == 1) | .[0]
            | select(.metadata.uid != $previous and .metadata.deletionTimestamp == null
                and any(.status.conditions[]?; .type == "Ready" and .status == "True"))
            | .metadata.name' "$target.list"); do
        (( SECONDS < deadline )) || fail "$kind did not produce one Ready Pod"
        sleep 1
    done
    capture_vm "$pod" "$target"
    jq -e --arg node "$node" --arg label "$label" '
        .spec.nodeName == $node and .spec.runtimeClassName == "microvm"
        and .spec.nodeSelector[$label] == "true" and .status.containerStatuses[0].restartCount == 0
    ' "$target.pod" >/dev/null || fail "$kind did not preserve runtime placement"
    parent="$target.pod"
    if [[ $kind == Deployment ]]; then
        local rs
        rs=$(jq -er '.metadata.ownerReferences[] | select(.controller and .kind == "ReplicaSet") | .name' "$parent")
        p get replicaset "$rs" -o json > "$target.rs"
        uid=$(jq -er .metadata.uid "$target.rs")
        jq -e --arg uid "$uid" 'any(.metadata.ownerReferences[]; .controller and .uid == $uid)' "$parent" >/dev/null
        parent="$target.rs"
    fi
    uid=$(jq -er .metadata.uid "$work/$name.created")
    jq -e --arg uid "$uid" --arg kind "$kind" '
        any(.metadata.ownerReferences[]; .controller and .uid == $uid and .kind == $kind)
    ' "$parent" >/dev/null || fail "$pod is outside the expected $kind ownership chain"
}

qualify_controller() {
    local kind=$1 name=vm-$2 evidence pod field=readyReplicas
    evidence="$work/$name.identity"
    if [[ $kind == StatefulSet ]]; then
        p create service clusterip "$name" --clusterip=None --tcp=80
    fi
    controller_manifest "$kind" "$name" > "$work/$name.json"
    p create -f "$work/$name.json" -o json > "$work/$name.created"
    controller_member "$kind" "$name" "$evidence"
    pod=$(jq -er .metadata.name "$evidence.pod")
    if [[ $kind == Job ]]; then
        # Keep the job alive for the KVM descriptor check before allowing a clean exit.
        p exec "$pod" -c app -- touch /tmp/complete
        p wait --for=condition=Complete --request-timeout=95s --timeout=90s "job/$name"
        pod_json "$pod" > "$work/$name.terminal"
        jq -e --slurpfile initial "$evidence" '
            .metadata.uid == $initial[0].uid and .status.phase == "Succeeded"
            and .status.containerStatuses[0].state.terminated.exitCode == 0
            and .status.containerStatuses[0].restartCount == 0
        ' "$work/$name.terminal" >/dev/null || fail "Job did not complete in its original Pod"
        field=succeeded
    elif [[ $kind == StatefulSet ]]; then
        [[ $pod == "$name-0" ]] || fail "unexpected StatefulSet ordinal"
        p delete pod "$pod" --request-timeout=95s --timeout=90s
        controller_member "$kind" "$name" "$evidence.replaced" "$(jq -er .uid "$evidence")"
        jq -es '.[0].uid != .[1].uid and .[0].boot != .[1].boot and .[0].id != .[1].id' \
            "$evidence" "$evidence.replaced" >/dev/null || fail "StatefulSet replacement reused its guest"
        evidence="$evidence.replaced"
        [[ $(jq -er .metadata.name "$evidence.pod") == "$pod" ]] || fail "StatefulSet ordinal changed"
    elif [[ $kind == DaemonSet ]]; then
        field=numberReady
    fi
    p wait --for="jsonpath={.status.$field}=1" --request-timeout=65s --timeout=60s "$2/$name"
    p get "$2/$name" -o json > "$work/$name.status"
    p delete "$2/$name" --cascade=foreground --request-timeout=125s --timeout=120s
    # The controller can disappear while its GC-owned Pod is terminating.
    local deadline=$((SECONDS + 60)) remaining
    while :; do
        remaining=$(p get pods -l "app=$name" -o json | jq -er '.items | length')
        [[ $remaining == 0 ]] && break
        (( SECONDS < deadline )) || fail "$kind left a Pod behind"
        sleep 1
    done
    assert_removed "$(jq -er .id "$evidence")" "$(jq -er .ip "$evidence")"
    if [[ $kind == StatefulSet ]]; then
        assert_removed "$(jq -er .id "$work/$name.identity")" "$(jq -er .ip "$work/$name.identity")"
        p delete service "$name"
    fi
    check "dedicated-$2"
}

# Exercise a single live controller guest at a time on the small node.
qualify_controller Deployment deployment
qualify_controller StatefulSet statefulset
qualify_controller DaemonSet daemonset
qualify_controller Job job
