# Placement only. Nodes need Ready status and distinct hostname labels.
case_def multi_inter_pod_affinity M1 120 "required and preferred pod placement with a cross-namespace peer"

t_multi_inter_pod_affinity() {
    use_ns workload
    local peers="${NS}-peers" nodes a b host_a host_b
    nodes=$(k get nodes -o json | python3 -c '
import json, sys
seen = set()
for node in json.load(sys.stdin)["items"]:
    hostname = node["metadata"].get("labels", {}).get("kubernetes.io/hostname")
    spec = node.get("spec", {})
    ready = any(c["type"] == "Ready" and c["status"] == "True" for c in node.get("status", {}).get("conditions", []))
    if not hostname or hostname in seen or not ready or spec.get("unschedulable"):
        continue
    if any(t["effect"] in ("NoSchedule", "NoExecute") for t in spec.get("taints", [])):
        continue
    seen.add(hostname)
    print(node["metadata"]["name"], hostname)
')
    read -r a host_a <<< "$(sed -n 1p <<< "$nodes")"
    read -r b host_b <<< "$(sed -n 2p <<< "$nodes")"
    [[ -n "$a" && -n "$b" ]] || { echo "needs two eligible nodes with distinct hostname labels" >&2; return 1; }

    use_case_peer_namespace "$peers"
    k -n "$peers" apply -f - >/dev/null <<YAML
apiVersion: v1
kind: Pod
metadata: {name: anchor, labels: {app: affinity-anchor}}
spec:
  nodeName: $a
  containers: [{name: pause, image: 'registry.k8s.io/pause:3.10'}]
YAML

    affinity_probe() { # name, pod affinity YAML fragment
        k -n "$NS" apply -f - >/dev/null <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  containers: [{name: pause, image: 'registry.k8s.io/pause:3.10'}]
  affinity:
    nodeAffinity:
      requiredDuringSchedulingIgnoredDuringExecution:
        nodeSelectorTerms:
        - matchExpressions:
          - {key: kubernetes.io/hostname, operator: In, values: ['$host_a', '$host_b']}
$2
YAML
    }

    local term
    term="topologyKey: kubernetes.io/hostname
        labelSelector: {matchLabels: {app: affinity-anchor}}
        namespaceSelector: {matchLabels: {kubernetes.io/metadata.name: $peers}}"
    affinity_probe required "    podAffinity:
      requiredDuringSchedulingIgnoredDuringExecution:
      - $term"
    affinity_probe preferred "    podAntiAffinity:
      preferredDuringSchedulingIgnoredDuringExecution:
      - weight: 100
        podAffinityTerm:
          topologyKey: kubernetes.io/hostname
          labelSelector: {matchLabels: {app: affinity-anchor}}
          namespaceSelector: {matchLabels: {kubernetes.io/metadata.name: $peers}}"
    affinity_probe blocked "    podAffinity:
      requiredDuringSchedulingIgnoredDuringExecution:
      - topologyKey: kubernetes.io/hostname
        labelSelector: {matchLabels: {app: affinity-anchor}}"

    k -n "$NS" wait --for=condition=PodScheduled pod/required pod/preferred --timeout=35s >/dev/null
    expect_eq "$(k -n "$NS" get pod required -o jsonpath='{.spec.nodeName}')" "$a"
    expect_eq "$(k -n "$NS" get pod preferred -o jsonpath='{.spec.nodeName}')" "$b"
    k -n "$NS" wait --for=condition=PodScheduled=False pod/blocked --timeout=35s >/dev/null
    expect_contains "$(k -n "$NS" get pod blocked -o jsonpath='{.status.conditions[?(@.type=="PodScheduled")].message}')" "didn't match pod affinity rules"
}
