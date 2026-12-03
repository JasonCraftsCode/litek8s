# E1: unchanged Secret API behavior under a storage encryption policy.
# Run on both stock Kubernetes v1.33.13 and litek8s with secrets selected.
# The native Raft fixture separately inspects each member's durable data.

case_def secret_storage_roundtrip E1 60 "selected Secrets and unselected ConfigMaps round trip through the same API"
t_secret_storage_roundtrip() {
    use_ns
    local first second
    first=$(k -n "$NS" create secret generic private --from-literal=marker=old-private -o jsonpath='{.metadata.resourceVersion}')
    k -n "$NS" create configmap public --from-literal=marker=public-value >/dev/null
    second=$(k -n "$NS" patch secret private --type merge -p '{"stringData":{"marker":"new-private"}}' -o jsonpath='{.metadata.resourceVersion}')
    [[ -n "$first" && -n "$second" && "$first" != "$second" ]]
    expect_eq "$(k -n "$NS" get secrets -o jsonpath='{.items[0].data.marker}')" "$(printf %s new-private | base64)"
    expect_eq "$(k -n "$NS" get configmap public -o jsonpath='{.data.marker}')" public-value
}

case_def secret_storage_watch_resume E1 60 "a Secret watch resumes from the create revision and observes update and delete"
t_secret_storage_watch_resume() {
    use_ns
    local rv
    rv=$(k -n "$NS" create secret generic watched --from-literal=marker=initial -o jsonpath='{.metadata.resourceVersion}')
    local updated
    updated=$(printf %s updated | base64)
    k -n "$NS" patch secret watched --type merge -p "{\"data\":{\"marker\":\"$updated\"}}" >/dev/null
    k -n "$NS" delete secret watched >/dev/null
    local events
    events=$(k get --raw "/api/v1/namespaces/$NS/secrets?watch=true&timeoutSeconds=5&resourceVersion=$rv&fieldSelector=metadata.name%3Dwatched")
    python3 -c '
import json, sys
events = [json.loads(line) for line in sys.stdin if line.strip()]
assert [(e["type"], e["object"]["data"]["marker"]) for e in events] == [("MODIFIED", sys.argv[1]), ("DELETED", sys.argv[1])], events
assert all(e["object"]["metadata"]["name"] == "watched" for e in events), events
' "$updated" <<<"$events"
}
