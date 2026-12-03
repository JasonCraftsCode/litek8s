# Shared workload for spec12-dual-stack-e2e.sh. Both targets run these assertions.
ns="spec12-dual-$(date +%s)-$$"
kn() { k -n "$ns" "$@"; }
cleanup_workload() {
  local rc=$?
  trap - EXIT
  if ((rc != 0)); then kn get pods,svc,endpointslices,networkpolicies -o wide >&2 || true; fi
  k delete namespace "$ns" --ignore-not-found --timeout=150s || rc=1
  exit "$rc"
}
trap cleanup_workload EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

k create namespace "$ns"
kn create serviceaccount fixture
kn apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: web, labels: {app: web}}
spec:
  hostname: web
  subdomain: headless
  nodeName: $node_a
  serviceAccountName: fixture
  terminationGracePeriodSeconds: 1
  containers:
  - name: web
    image: $image
    command: [sh, -ec, 'echo dual-stack > /tmp/index.html; exec httpd -f -p 8080 -h /tmp']
    readinessProbe: {httpGet: {path: /, port: 8080}}
---
apiVersion: v1
kind: Service
metadata: {name: dual}
spec:
  ipFamilyPolicy: RequireDualStack
  ipFamilies: [IPv6, IPv4]
  type: NodePort
  selector: {app: web}
  ports: [{name: http, port: 80, targetPort: 8080}]
---
apiVersion: v1
kind: Service
metadata: {name: headless}
spec:
  clusterIP: None
  ipFamilyPolicy: PreferDualStack
  selector: {app: web}
  ports: [{name: http, port: 8080}]
---
apiVersion: v1
kind: Service
metadata: {name: default-v4}
spec:
  selector: {app: web}
  ports: [{name: http, port: 80, targetPort: 8080}]
YAML
for access in allowed denied; do
  kn run "$access" --image="$image" --restart=Never --labels="access=$access" \
    --overrides="{\"spec\":{\"nodeName\":\"$node_b\",\"serviceAccountName\":\"fixture\",\"terminationGracePeriodSeconds\":1}}" \
    --command -- sleep 1800
done
kn wait --for=condition=Ready pod/web pod/allowed pod/denied --timeout=150s
for pod in web allowed denied; do
  kn get pod "$pod" -o json | jq -e '
    .status.podIP == .status.podIPs[0].ip and .status.hostIP == .status.hostIPs[0].ip and
    all(([.status.podIPs[].ip], [.status.hostIPs[].ip]);
      length == 2 and (.[0] | contains(".")) and (.[1] | contains(":")))'
done

pod4=$(kn get pod web -o jsonpath='{.status.podIPs[0].ip}')
pod6=$(kn get pod web -o jsonpath='{.status.podIPs[1].ip}')
svc6=$(kn get svc dual -o jsonpath='{.spec.clusterIPs[0]}')
svc4=$(kn get svc dual -o jsonpath='{.spec.clusterIPs[1]}')
legacy_ip=$(kn get svc default-v4 -o jsonpath='{.spec.clusterIP}')
nodeport=$(kn get svc dual -o jsonpath='{.spec.ports[0].nodePort}')
kn get svc dual -o json | jq -e '
  .spec.ipFamilyPolicy == "RequireDualStack" and .spec.ipFamilies == ["IPv6", "IPv4"] and
  .spec.clusterIP == .spec.clusterIPs[0] and (.spec.clusterIPs[0] | contains(":")) and (.spec.clusterIPs[1] | contains("."))'
kn get svc default-v4 -o json | jq -e '
  .spec.ipFamilyPolicy == "SingleStack" and .spec.ipFamilies == ["IPv4"] and .spec.clusterIPs == [.spec.clusterIP]'

slices() {
  kn get endpointslices -l "kubernetes.io/service-name=$1" -o json | jq -e \
    --arg ip4 "$pod4" --arg ip6 "$pod6" --arg node "$node_a" --arg families "$2" '
    ([.items[].addressType] | sort) == ($families | split(",")) and
    all(.items[];
      .addressType as $family |
      (.endpoints | length == 1) and
      all(.endpoints[];
        .conditions == {ready: true, serving: true, terminating: false} and
        .nodeName == $node and .targetRef.kind == "Pod" and .targetRef.name == "web" and
        .addresses == [if $family == "IPv4" then $ip4 else $ip6 end]))'
}
poll 45 slices dual IPv4,IPv6
poll 45 slices headless IPv4,IPv6
poll 45 slices default-v4 IPv4
pod_fetch() { [[ "$(kn exec "$1" -- wget -q -T 3 -O- "http://$2/")" == dual-stack ]]; }
pod_blocked() {
  local output
  output=$(kn exec denied -- wget -T 3 -O- "http://$1/" 2>&1) && return 1
  [[ "$output" == *'exit code 1'* && ( "$output" == *'timed out'* || "$output" == *'Connection refused'* ) ]]
}
dns_answer() {
  local kind=$1 name=$2 address=$3
  kn exec allowed -- nslookup "-type=$kind" "$name." | awk -v ip="$address" '
    /^Address/ && $NF == ip { found = 1 }
    END { exit !found }'
}
for tuple in "dual $svc4 $svc6" "headless $pod4 $pod6" "web.headless $pod4 $pod6"; do
  read -r name ip4 ip6 <<< "$tuple"
  poll 45 dns_answer A "$name.$ns.svc.cluster.local" "$ip4"
  poll 45 dns_answer AAAA "$name.$ns.svc.cluster.local" "$ip6"
done
poll 45 dns_answer A "default-v4.$ns.svc.cluster.local" "$legacy_ip"

for url in "$pod4:8080" "[$pod6]:8080" "$svc4:80" "[$svc6]:80" "$legacy_ip:80" "$b_ip:$nodeport" "[$b_v6]:$nodeport"; do
  poll 45 pod_fetch allowed "$url"
  poll 45 pod_fetch denied "$url"
done

log 'verifying selective ingress policy over both Pod and Service families'
kn apply -f - <<'YAML'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: web-ingress}
spec:
  podSelector: {matchLabels: {app: web}}
  policyTypes: [Ingress]
  ingress:
  - from:
    - podSelector: {matchLabels: {access: allowed}}
    ports: [{protocol: TCP, port: 8080}]
YAML
for url in "$pod4:8080" "[$pod6]:8080" "$svc4:80" "[$svc6]:80" "$legacy_ip:80"; do
  poll 45 pod_blocked "$url"
  pod_fetch allowed "$url"
done
kn delete networkpolicy web-ingress
for url in "$pod4:8080" "[$pod6]:8080" "$svc4:80" "[$svc6]:80" "$legacy_ip:80"; do
  poll 45 pod_fetch denied "$url"
done

for node in "$node_a" "$node_b"; do
  for save in iptables-save ip6tables-save; do
    rules=$(vm ssh "$node" "sudo $save")
    [[ "$rules" == *':KUBE-SERVICES '* && "$rules" == *"$ns/dual:http"* ]]
    [[ "$rules" != *'LITEK8S-SERVICES'* ]]
  done
done
log 'IPv4 and IPv6 Pod, ClusterIP, NodePort, DNS and NetworkPolicy checks passed'
