# Spec 12, Piece 11. Run on disposable Linux clusters with two IPv4 Nodes:
# SPEC12_LB_MODE=bundled|external|reference compat/run.sh --tiers S11
# Ports 18080 and 18081 must be free. The reference is stock kubeadm
# Kubernetes v1.33.13 with kube-proxy and no cloud or class controller.

case_def service_loadbalancer_ownership S11 360 "bundled and external LoadBalancers keep their status and listeners separate"

lb_field() {
    k -n "$NS" get svc "$1" -o "jsonpath=$2"
}

lb_http_code() {
    k -n "$NS" exec client -- curl -s --max-time 3 -o /dev/null -w '%{http_code}' "http://$1:$2/$3"
}

lb_http_is() {
    expect_eq "$(lb_http_code "$1" "$2" "$3")" "$4"
}

lb_host_http_is() {
    local code
    code=$(k -n "$NS" exec "$1" -- curl -s --max-time 3 -o /dev/null -w '%{http_code}' "http://$2:$3/" 2>/dev/null || true)
    expect_eq "$code" "$4"
}

lb_port_closed() {
    # time_connect remains zero when the TCP handshake never completed.
    local elapsed
    elapsed=$(k -n "$NS" exec client -- curl -s --connect-timeout 1 --max-time 3 -o /dev/null -w '%{time_connect}' "http://$1:$2/" 2>/dev/null || true)
    [[ "$elapsed" == 0.000000 ]]
}

lb_has_ingress() {
    [[ -n "$(lb_field "$1" '{.status.loadBalancer.ingress[0].ip}')" ]]
}

t_service_loadbalancer_ownership() {
    local mode=${SPEC12_LB_MODE:?set SPEC12_LB_MODE to bundled, external, or reference}
    case "$mode" in
        bundled|external)
            k get --raw /litek8s/v1/integrations | python3 -c 'import json,sys; assert json.load(sys.stdin)["loadBalancerOwner"] == sys.argv[1]' "$mode"
            ;;
        reference)
            k get --raw /version | python3 -c 'import json,sys; assert json.load(sys.stdin)["gitVersion"] == "v1.33.13"'
            ;;
        *) echo "unexpected SPEC12_LB_MODE: $mode" >&2; return 1 ;;
    esac
    use_ns workload
    k -n "$NS" create -f - <<'YAML'
apiVersion: v1
kind: Service
metadata:
  name: classless
spec:
  type: LoadBalancer
  selector: {app: frontend}
  ports: [{port: 18080, targetPort: 8080}]
---
apiVersion: v1
kind: Service
metadata:
  name: external
spec:
  type: LoadBalancer
  loadBalancerClass: example.net/frontend
  externalTrafficPolicy: Local
  allocateLoadBalancerNodePorts: false
  selector: {app: frontend}
  ports: [{port: 18081, targetPort: 8080}]
---
apiVersion: v1
kind: Pod
metadata:
  name: frontend
  labels: {app: frontend}
spec:
  containers:
  - name: http
    image: busybox:1.36
    command: [sh, -ec, 'mkdir -p /www; echo frontend >/www/index.html; exec httpd -f -p 8080 -h /www']
    readinessProbe: {httpGet: {port: 8080, path: /}}
YAML
    k -n "$NS" run client --image=curlimages/curl:8.10.1 --restart=Never --command -- sleep 3600
    k -n "$NS" wait --for=condition=Ready pod/client pod/frontend --timeout=120s

    local node ip peer_node peer health port output status caller caller_node data_ip
    node=$(k -n "$NS" get pod frontend -o jsonpath='{.spec.nodeName}')
    ip=$(k get node "$node" -o jsonpath='{.status.addresses[?(@.type=="InternalIP")].address}')
    read -r peer_node peer < <(k get nodes -o json | python3 -c '
import json, sys
print(*next((n["metadata"]["name"], a["address"]) for n in json.load(sys.stdin)["items"]
            if n["metadata"]["name"] != sys.argv[1] for a in n["status"]["addresses"]
            if a["type"] == "InternalIP"))' "$node")
    [[ -n "$ip" && -n "$peer" ]]
    health=$(lb_field external '{.spec.healthCheckNodePort}')
    [[ "$health" -ge 30000 && "$health" -le 32767 ]]
    expect_eq "$(lb_field external '{.spec.ports[0].nodePort}')" ""
    expect_eq "$(lb_field external '{.status.loadBalancer.ingress}')" ""
    wait_for 20 lb_http_is "$ip" "$health" healthz 200
    wait_for 20 lb_http_is "$peer" "$health" healthz 503
    wait_for 20 lb_port_closed "$ip" 18081

    k -n "$NS" patch svc external --subresource=status --type=merge -p '{"status":{"loadBalancer":{"ingress":[{"hostname":"test.example.net"}]}}}'
    status=$(lb_field external '{.status.loadBalancer.ingress}')
    expect_contains "$status" test.example.net
    if output=$(k -n "$NS" patch svc external --type=merge -p '{"spec":{"loadBalancerClass":null}}' 2>&1); then
        echo "the API removed the class of a LoadBalancer Service" >&2
        return 1
    fi
    expect_contains "$output" spec.loadBalancerClass
    if output=$(k -n "$NS" patch svc classless --type=merge -p '{"spec":{"loadBalancerClass":"example.net/frontend"}}' 2>&1); then
        echo "the API added a class to an existing LoadBalancer Service" >&2
        return 1
    fi
    expect_contains "$output" spec.loadBalancerClass
    k -n "$NS" patch svc external --type=merge -p '{"spec":{"allocateLoadBalancerNodePorts":true}}'
    port=$(lb_field external '{.spec.ports[0].nodePort}')
    [[ "$port" -ge 30000 && "$port" -le 32767 && "$port" != "$health" ]]
    k -n "$NS" patch svc external --type=merge -p '{"spec":{"allocateLoadBalancerNodePorts":false}}'
    expect_eq "$(lb_field external '{.spec.ports[0].nodePort}')" "$port"
    wait_for 20 lb_http_is "$ip" "$port" "" 200
    for caller in peer-host endpoint-host; do
        caller_node=$node
        if [[ "$caller" == peer-host ]]; then caller_node=$peer_node; fi
        k -n "$NS" run "$caller" --image=curlimages/curl:8.10.1 --restart=Never \
            --overrides "{\"spec\":{\"nodeName\":\"$caller_node\",\"hostNetwork\":true}}" --command -- sleep 3600
    done
    k -n "$NS" wait --for=condition=Ready pod/peer-host pod/endpoint-host --timeout=120s
    # Both requests target the node without a local endpoint. Only the
    # request originating on that host can use the remote endpoint.
    wait_for 20 lb_host_http_is peer-host "$peer" "$port" 200
    lb_host_http_is endpoint-host "$peer" "$port" 000
    k -n "$NS" run endpoint-pod --image=curlimages/curl:8.10.1 --restart=Never \
        --overrides "{\"spec\":{\"nodeName\":\"$node\"}}" --command -- sleep 3600
    k -n "$NS" wait --for=condition=Ready pod/endpoint-pod --timeout=120s
    # Stock NodePort may require an endpoint on the destination node even
    # for an in-cluster client. The bundled proxy routes this peer NodePort.
    data_ip=$peer
    if [[ "$mode" == reference ]]; then data_ip=$ip; fi
    wait_for 20 lb_host_http_is endpoint-pod "$data_ip" "$port" 200
    wait_for 20 lb_host_http_is endpoint-pod "$peer" "$health" 503
    # Policy can see the NodePort or the backend target after translation.
    k -n "$NS" apply -f - <<YAML
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: peer-node-ports
spec:
  podSelector:
    matchLabels: {run: endpoint-pod}
  policyTypes: [Egress]
  egress:
  - to:
    - ipBlock: {cidr: "$data_ip/32"}
    ports:
    - {protocol: TCP, port: $port}
  - to:
    - podSelector: {matchLabels: {app: frontend}}
    ports:
    - {protocol: TCP, port: 8080}
YAML
    wait_for 20 lb_host_http_is endpoint-pod "$data_ip" "$port" 200
    wait_for 20 lb_host_http_is endpoint-pod "$peer" "$health" 000
    k -n "$NS" patch networkpolicy peer-node-ports --type=json \
        -p "[{\"op\":\"add\",\"path\":\"/spec/egress/-\",\"value\":{\"to\":[{\"ipBlock\":{\"cidr\":\"$peer/32\"}}],\"ports\":[{\"protocol\":\"TCP\",\"port\":$health}]}}]"
    wait_for 20 lb_host_http_is endpoint-pod "$peer" "$health" 503
    k -n "$NS" delete networkpolicy peer-node-ports
    if [[ -n "${SPEC12_RESTART_HOOK:-}" ]]; then
        "$SPEC12_RESTART_HOOK" server
        wait_for 30 lb_http_is "$ip" "$port" "" 200
        wait_for 20 lb_http_is "$peer" "$health" healthz 503
    fi

    if [[ "$mode" == bundled ]]; then
        wait_for 20 lb_has_ingress classless
        wait_for 20 lb_http_is "$ip" 18080 "" 200
    else
        expect_eq "$(lb_field classless '{.status.loadBalancer.ingress}')" ""
        wait_for 20 lb_port_closed "$ip" 18080
        k -n "$NS" patch svc classless --subresource=status --type=merge -p '{"status":{"loadBalancer":{"ingress":[{"ip":"192.0.2.42"}]}}}'
        k -n "$NS" annotate svc classless checked=true
        expect_eq "$(lb_field classless '{.status.loadBalancer.ingress[0].ip}')" 192.0.2.42
    fi
    expect_eq "$(lb_field external '{.status.loadBalancer.ingress}')" "$status"
    k -n "$NS" patch svc classless --type=merge -p '{"spec":{"type":"ClusterIP"}}'
    expect_eq "$(lb_field classless '{.status.loadBalancer.ingress}')" ""
    wait_for 20 lb_port_closed "$ip" 18080
    k -n "$NS" delete svc external
    wait_for 20 lb_port_closed "$ip" "$health"
    wait_for 20 lb_port_closed "$ip" "$port"
}
