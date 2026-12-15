#!/usr/bin/env bash
# End to end check of the overlay across NAT (docs/networking.md): three
# fresh Ubuntu 24.04 VMs (bench/vm.sh) on one LAN that stands for the
# Internet. lkn1 runs the API server and is a node with a public address
# (the relay); lkn2 and lkn3 are two homes: each runs its agent in a network
# namespace behind its own NAT (both homes use 10.99.0.0/24, like two home
# routers), so nothing reaches them from outside unless they send first.
#
# Phases, all through kubectl on lkn1:
#   1. relay:   the homes cannot reach each other (Linux NATs remap the port
#               of a flow that meets an unanswered packet from the other
#               side, so neither can punch through): lkn2 <-> lkn3 go through
#               lkn1; pod-to-pod and Services both ways, Local NodePort source
#               addresses, relayed bytes in the metrics and `litek8s tree`
#   2. direct:  lkn3's router forwards UDP 51820 (the endpoint lkn1 saw it
#               at): the homes go direct, nothing is relayed
#   3. block:   that path breaks: back through lkn1, traffic recovers
#   4. unblock: direct again
#   5. the M1 (multi-node) and M2 (relay) tiers of the compat corpus, with
#      node power and path blocking provided by this script
#   6. repeat the Local NodePort check on direct and relayed routes using
#      distinct advertised node addresses on the same overlapping LANs
#
#   bench/nat-e2e.sh                run it (VMs stay up on failure)
#   bench/nat-e2e.sh down           stop the VMs and the tunnel
#   bench/nat-e2e.sh phases         run the phases again on the VMs up
#   bench/nat-e2e.sh block A B      cut the path between nodes A and B
#   bench/nat-e2e.sh unblock A B
#   bench/nat-e2e.sh forward N on|off   port forward UDP 51820 on home N's router
#   bench/nat-e2e.sh kubeconfig     print the kubeconfig path
#
# Env: LITEK8S_BIN (a linux binary; default: bench/build-linux.sh),
# E2E_KEEP=1 keeps the VMs after a pass, E2E_PHASES (default "1 2 3 4 5 6"),
# E2E_SYMMETRIC=1 makes lkn3's NAT symmetric (random ports),
# E2E_REGISTRY_MIRROR (optional public image mirror), E2E_KUBE_PORT (16472),
# BENCH_LAN_PORT (47750).
# On an x86_64 Linux host (omarchy) use BENCH_LAN_MCAST=1.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
WORK="${BENCH_WORK:-$HERE/.work}"
VM="$HERE/vm.sh"
# shellcheck source=stage-shim.sh
source "$HERE/stage-shim.sh"
STATE="$WORK/nat-e2e"
KPORT="${E2E_KUBE_PORT:-16472}"
SSH_BASE="${E2E_SSH_BASE:-2451}"
export BENCH_LAN_PORT="${BENCH_LAN_PORT:-47750}"
KCFG="$STATE/kubeconfig"
SERVER_KCFG=/var/lib/litek8s/apiserver/nat-admin.kubeconfig
HOMES=(lkn2 lkn3)
SERVER=lkn1
HOME_IP=10.99.0.2
mkdir -p "$STATE"

log() { echo "[nat-e2e $(date +%H:%M:%S)] $*" >&2; }
fail() { log "FAIL: $*"; exit 1; }
k() { kubectl --kubeconfig "$KCFG" --request-timeout=15s "$@"; }
r() { "$VM" ssh "$@"; }
ssh_port() { echo $((SSH_BASE + ${1#lkn} - 1)); }
lan_ip() { echo "192.168.77.$((50 + ${1#lkn}))"; }
distinct_home_ip() { echo "10.99.0.$((50 + ${1#lkn}))"; }
is_home() { [[ " ${HOMES[*]} " == *" $1 "* ]]; }

wait_until() { # secs description cmd...
  local secs=$1 what=$2 deadline
  shift 2
  deadline=$((SECONDS + secs))
  until "$@" >/dev/null 2>&1; do
    ((SECONDS < deadline)) || fail "timed out after ${secs}s: $what"
    sleep 2
  done
}

binary() {
  if [[ -n "${LITEK8S_BIN:-}" ]]; then echo "$LITEK8S_BIN"; else "$HERE/build-linux.sh" "$([[ "$(uname -m)" == x86_64 ]] && echo amd64 || echo arm64)"; fi
}

install_node() { # name binary
  r "$1" 'command -v crun >/dev/null || { sudo apt-get update -qq >/dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq crun iptables conntrack >/dev/null; }'
  "$VM" scp "$1" "$2" /tmp/litek8s
  bench_stage_shim "$VM" "$1" "$2"
  r "$1" 'sudo install -m 0755 /tmp/litek8s /usr/local/bin/litek8s && rm /tmp/litek8s'
  if [[ -n ${E2E_REGISTRY_MIRROR:-} ]]; then
    printf 'mirrors:\n  docker.io:\n    endpoint: ["%s"]\n' "$E2E_REGISTRY_MIRROR" |
      r "$1" 'sudo install -d -m 0755 /etc/litek8s &&
        sudo tee /etc/litek8s/registries.yaml >/dev/null'
  fi
}

# A home: the agent's network namespace behind a NAT on the VM, set up at
# every boot before the agent starts.
home_net() { # name
  local masq="-j MASQUERADE"
  [[ "${E2E_SYMMETRIC:-}" == 1 && "$1" == lkn3 ]] && masq="-j MASQUERADE --random-fully"
  cat <<EOF
#!/bin/sh
set -e
ip netns add home 2>/dev/null || true
ip link show home0 >/dev/null 2>&1 || ip link add home0 type veth peer name eth0 netns home
ip addr replace 10.99.0.1/24 dev home0
ip link set home0 up
ip -n home link set lo up
ip -n home addr replace $(distinct_home_ip "$1")/32 dev lo
ip -n home addr replace $HOME_IP/24 dev eth0
ip -n home link set eth0 up
ip -n home route replace default via 10.99.0.1
sysctl -qw net.ipv4.ip_forward=1
iptables -t nat -C POSTROUTING -s 10.99.0.0/24 $masq 2>/dev/null || iptables -t nat -A POSTROUTING -s 10.99.0.0/24 $masq
iptables -N LKNAT-BLOCK 2>/dev/null || true
iptables -C FORWARD -j LKNAT-BLOCK 2>/dev/null || iptables -I FORWARD 1 -j LKNAT-BLOCK
EOF
}

units() { # name
  local name=$1 node_ip=${2:-$HOME_IP}
  if [[ "$name" == "$SERVER" ]]; then
    cat <<EOF
[Unit]
Description=litek8s API server (and local node)
After=network-online.target
Wants=network-online.target
StartLimitIntervalSec=0

[Service]
Environment=LITEK8S_HOME=/var/lib/litek8s/home
ExecStart=/usr/local/bin/litek8s apiserver --listen 0.0.0.0:6443 --data-dir /var/lib/litek8s/apiserver --kubeconfig $SERVER_KCFG --node-ip $(lan_ip "$name") --cluster-dns $(lan_ip "$name"):53 --runtime crun --node-monitor-grace-period 40s
Restart=always
RestartSec=2
KillMode=process
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
  else
    cat <<EOF
[Unit]
Description=litek8s node agent (behind NAT)
After=network-online.target lk-home-net.service
Requires=lk-home-net.service
StartLimitIntervalSec=0

[Service]
Environment=LITEK8S_HOME=/var/lib/litek8s/home
EnvironmentFile=/etc/litek8s/agent.env
# ip netns exec also mounts the namespace's own /sys (crun looks up links
# there; systemd's NetworkNamespacePath= would leave the host's), without
# the cgroup tree: mount it again.
ExecStart=/usr/sbin/ip netns exec home /bin/sh -c 'mount -t cgroup2 cgroup2 /sys/fs/cgroup && exec /usr/local/bin/litek8s agent --join https://$(lan_ip "$SERVER"):6443 --node-ip $node_ip --node-dir /var/lib/litek8s/node-agent --runtime crun'
Restart=always
RestartSec=2
KillMode=process
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
  fi
}

home_unit() {
  cat <<'EOF'
[Unit]
Description=A home network behind NAT for the litek8s agent
After=network-online.target
Wants=network-online.target
Before=litek8s-agent.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/lk-home-net

[Install]
WantedBy=multi-user.target
EOF
}

start_server() {
  units "$SERVER" | r "$SERVER" 'sudo tee /etc/systemd/system/litek8s-apiserver.service >/dev/null'
  r "$SERVER" 'sudo systemctl daemon-reload && sudo systemctl enable --now litek8s-apiserver >/dev/null 2>&1; sudo systemctl restart litek8s-apiserver'
  for _ in $(seq 1 60); do
    r "$SERVER" "sudo test -s /var/lib/litek8s/apiserver/join-token && sudo test -s '$SERVER_KCFG'" 2>/dev/null && break
    sleep 1
  done
  r "$SERVER" 'sudo cat /var/lib/litek8s/apiserver/join-token' >"$STATE/token"
}

start_home() { # name
  local name=$1
  home_net "$name" | r "$name" 'sudo tee /usr/local/sbin/lk-home-net >/dev/null && sudo chmod 755 /usr/local/sbin/lk-home-net'
  home_unit | r "$name" 'sudo tee /etc/systemd/system/lk-home-net.service >/dev/null'
  units "$name" | r "$name" 'sudo tee /etc/systemd/system/litek8s-agent.service >/dev/null'
  printf 'LITEK8S_TOKEN=%s\n' "$(cat "$STATE/token")" | r "$name" 'sudo mkdir -p /etc/litek8s && sudo tee /etc/litek8s/agent.env >/dev/null && sudo chmod 600 /etc/litek8s/agent.env'
  # Processes in the namespace cannot use systemd-resolved's 127.0.0.53.
  r "$name" 'sudo ln -sf /run/systemd/resolve/resolv.conf /etc/resolv.conf'
  r "$name" 'sudo systemctl daemon-reload && sudo systemctl enable lk-home-net litek8s-agent >/dev/null 2>&1; sudo systemctl restart lk-home-net litek8s-agent'
}

tunnel() {
  local pidfile="$STATE/tunnel.pid" key cluster port
  [[ -f "$pidfile" ]] && kill "$(cat "$pidfile")" 2>/dev/null || true
  key="$("$VM" key)"
  port=$(cat "$WORK/vms/$SERVER/port")
  (
    while true; do
      ssh -i "$key" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
        -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o ExitOnForwardFailure=yes \
        -N -L "127.0.0.1:$KPORT:127.0.0.1:6443" -p "$port" bench@127.0.0.1 || true
      sleep 2
    done
  ) >/dev/null 2>&1 &
  echo $! >"$pidfile"
  (umask 077; r "$SERVER" "sudo cat '$SERVER_KCFG'" > "$KCFG.tmp")
  cluster=$(kubectl --kubeconfig "$KCFG.tmp" config view --minify -o jsonpath='{.contexts[0].context.cluster}')
  test -n "$cluster"
  kubectl --kubeconfig "$KCFG.tmp" config set-cluster "$cluster" \
    --server="https://127.0.0.1:$KPORT" --tls-server-name=kubernetes.default.svc >/dev/null
  mv "$KCFG.tmp" "$KCFG"
  wait_until 60 "the authenticated API server through the tunnel" k get nodes
}

# Cut (or restore) the path between two nodes: on each home, drop what its
# NAT forwards to or from the other node's public address.
cmd_block() { # a b
  local a=$1 b=$2 x y
  for x in "$a" "$b"; do
    y=$([[ "$x" == "$a" ]] && echo "$b" || echo "$a")
    is_home "$x" || fail "block: $x is not a home node"
    r "$x" "sudo iptables -C LKNAT-BLOCK -d $(lan_ip "$y") -j DROP 2>/dev/null || { sudo iptables -A LKNAT-BLOCK -d $(lan_ip "$y") -j DROP; sudo iptables -A LKNAT-BLOCK -s $(lan_ip "$y") -j DROP; }"
  done
}

# A port forward of UDP 51820 on a home's router to its node (on|off).
cmd_forward() { # node on|off
  local rule="PREROUTING -d $(lan_ip "$1") -p udp --dport 51820 -j DNAT --to-destination $HOME_IP:51820"
  if [[ "$2" == on ]]; then
    # NAT rules apply to new flows: drop the one the other home's attempts
    # keep alive (a router reloading its firewall does the same).
    r "$1" "sudo iptables -t nat -C $rule 2>/dev/null || sudo iptables -t nat -I $rule; sudo conntrack -D -p udp -d $(lan_ip "$1") --dport 51820 >/dev/null 2>&1 || true"
  else
    r "$1" "sudo iptables -t nat -D $rule 2>/dev/null || true"
  fi
}

cmd_unblock() { # a b
  local x
  for x in "$1" "$2"; do
    is_home "$x" && r "$x" 'sudo iptables -F LKNAT-BLOCK'
  done
}

# What node <a> reports for peer <b> (direct/unreachable) and its route.
peer_state() { k get node "$1" -o jsonpath='{.metadata.annotations.litek8s\.dev/wireguard-peers}' | python3 -c "import json,sys; print(json.load(sys.stdin).get('$2',{}).get('state',''))" 2>/dev/null; }
route() { k get node "$1" -o jsonpath='{.metadata.annotations.litek8s\.dev/wireguard-routes}' | python3 -c "import json,sys; print(json.load(sys.stdin).get('$2',''))" 2>/dev/null; }
both_direct() { [[ "$(peer_state lkn2 lkn3)" == direct && "$(peer_state lkn3 lkn2)" == direct && "$(route lkn2 lkn3)" == direct && "$(route lkn3 lkn2)" == direct ]]; }
both_relayed() { [[ "$(route lkn2 lkn3)" == "via $SERVER" && "$(route lkn3 lkn2)" == "via $SERVER" ]]; }
relayed_bytes() { r "$SERVER" "sudo iptables -t filter -nvxL LITEK8S-OVERLAY | awk '\$3==\"ACCEPT\"{print \$2}'"; }

workload() {
  k create namespace nat >/dev/null 2>&1 || true
  for n in lkn2 lkn3; do
    k -n nat apply -f - >/dev/null <<EOF
apiVersion: v1
kind: Pod
metadata: {name: on-$n, labels: {app: who, at: $n}}
spec:
  nodeSelector: {kubernetes.io/hostname: $n}
  containers:
  - name: httpd
    image: busybox:1.36
    command:
    - sh
    - -ec
    - |
      mkdir -p /www/cgi-bin
      hostname > /www/index.html
      printf '%s\n' '#!/bin/sh' 'echo Content-Type: text/plain' 'echo' 'hostname' 'echo "\$REMOTE_ADDR"' > /www/cgi-bin/clientip
      chmod +x /www/cgi-bin/clientip
      exec httpd -f -p 0.0.0.0:8080 -h /www
    readinessProbe: {httpGet: {port: 8080, path: /}}
---
apiVersion: v1
kind: Service
metadata: {name: svc-$n}
spec:
  selector: {at: $n}
  ports: [{port: 80, targetPort: 8080}]
---
apiVersion: v1
kind: Service
metadata: {name: local-$n}
spec:
  type: NodePort
  externalTrafficPolicy: Local
  selector: {at: $n}
  ports: [{port: 80, targetPort: 8080}]
---
apiVersion: v1
kind: Pod
metadata: {name: host-$n}
spec:
  hostNetwork: true
  nodeSelector: {kubernetes.io/hostname: $n}
  containers:
  - name: client
    image: busybox:1.36
    command: [sleep, "3600"]
EOF
  done
  k -n nat wait --for=condition=Ready pod/on-lkn2 pod/on-lkn3 pod/host-lkn2 pod/host-lkn3 --timeout=240s >/dev/null || fail "workload pods not Ready"
}

# Both ways, by pod IP, Service name (DNS) and ClusterIP.
traffic() {
  local from to ip
  for from in lkn2 lkn3; do
    to=$([[ "$from" == lkn2 ]] && echo lkn3 || echo lkn2)
    ip=$(k -n nat get pod "on-$to" -o jsonpath='{.status.podIP}')
    [[ "$(k -n nat exec "on-$from" -- wget -qO- -T 3 "http://$ip:8080/")" == "on-$to" ]] || return 1
    [[ "$(k -n nat exec "on-$from" -- wget -qO- -T 3 "http://svc-$to/")" == "on-$to" ]] || return 1
  done
}

# Each home dials its own NodePort with the only endpoint on the other
# home. Check the backend identity and the peer address it actually sees.
local_node_port_traffic() { # overlap|distinct
  local mode=${1:-overlap} from to port ip payload
  for from in "${HOMES[@]}"; do
    to=$([[ "$from" == lkn2 ]] && echo lkn3 || echo lkn2)
    port=$(k -n nat get svc "local-$to" -o jsonpath='{.spec.ports[0].nodePort}') || return 1
    ip=$HOME_IP
    if [[ "$mode" == distinct ]]; then ip=$(distinct_home_ip "$from"); fi
    payload=$(k -n nat exec "host-$from" -- wget -qO- -T 3 "http://$ip:$port/cgi-bin/clientip") || return 1
    [[ "$payload" == "$(printf 'on-%s\n%s' "$to" "$ip")" ]] || {
      log "$from expected on-$to to see $ip, got $payload"
      return 1
    }
  done
}

# Seconds until traffic works again (polls every second).
recovery() { # max
  local start=$SECONDS
  until traffic >/dev/null 2>&1; do
    ((SECONDS - start < $1)) || { echo -1; return; }
    sleep 1
  done
  echo $((SECONDS - start))
}

phase_relay() {
  log "1. relay: the homes cannot reach each other (two NATs that remap ports), lkn1 relays"
  local before after t
  t=$SECONDS
  wait_until 300 "lkn2 <-> lkn3 routed via $SERVER" both_relayed
  log "   relayed after $((SECONDS - t))s"
  t=$(recovery 120)
  [[ "$t" -ge 0 ]] || fail "traffic between the homes (relayed)"
  before=$(relayed_bytes)
  for _ in 1 2 3; do traffic || fail "traffic between the homes (relayed)"; done
  after=$(relayed_bytes)
  ((after > before)) || fail "nothing relayed by $SERVER ($before -> $after bytes)"
  wait_until 30 "Local NodePort preserves the host source over the relay" local_node_port_traffic
  log "   pod IP + Service both ways; relayed through $SERVER: $before -> $after bytes"
  # The metrics API sees it too, and `litek8s tree` shows the route.
  wait_until 90 "relayed bytes in the metrics" bash -c "kubectl --kubeconfig '$KCFG' get --raw '/prometheus/api/v1/query?query=litek8s_overlay_relayed_bytes_total' | grep -q '\"$SERVER\"'"
  wait_until 90 "peer metrics show lkn3 relayed" bash -c "kubectl --kubeconfig '$KCFG' get --raw '/prometheus/api/v1/query?query=litek8s_overlay_peer_relayed%3D%3D1' | grep -q '\"lkn3\"'"
  r "$SERVER" "sudo env KUBECONFIG='$SERVER_KCFG' /usr/local/bin/litek8s tree --once" |
    tee "$STATE/tree.txt" >&2
  grep -q "Node lkn2 .*overlay: lkn3 via $SERVER" "$STATE/tree.txt" || fail "litek8s tree does not show lkn2's route to lkn3"
}

phase_direct() {
  log "2. direct: lkn3's router forwards UDP 51820; the homes go direct"
  local before after t=$SECONDS
  cmd_forward lkn3 on
  wait_until 400 "lkn2 <-> lkn3 direct" both_direct
  log "   direct after $((SECONDS - t))s"
  echo "relayed_to_direct_secs=$((SECONDS - t))" >>"$STATE/results"
  traffic || fail "traffic between the homes (direct)"
  before=$(relayed_bytes)
  for _ in 1 2 3; do traffic || fail "traffic between the homes (direct)"; done
  wait_until 30 "Local NodePort preserves the host source over the direct route" local_node_port_traffic
  after=$(relayed_bytes)
  ((after == before)) || fail "still relaying with a direct path ($before -> $after bytes)"
  log "   traffic ok, nothing relayed"
}

phase_block() {
  log "3. block: the direct path between the homes breaks"
  local t
  cmd_block lkn2 lkn3
  t=$(recovery 240)
  [[ "$t" -ge 0 ]] || fail "traffic did not come back after the path was cut"
  log "   traffic back after ${t}s"
  echo "block_recovery_secs=$t" >>"$STATE/results"
  wait_until 120 "lkn2 <-> lkn3 routed via $SERVER" both_relayed
  traffic || fail "traffic between the homes (relayed again)"
}

phase_unblock() {
  log "4. unblock: the direct path is back"
  local before after t=$SECONDS
  cmd_unblock lkn2 lkn3
  wait_until 400 "lkn2 <-> lkn3 direct again" both_direct
  log "   direct again after $((SECONDS - t))s"
  echo "unblock_direct_secs=$((SECONDS - t))" >>"$STATE/results"
  before=$(relayed_bytes)
  for _ in 1 2 3; do traffic || fail "traffic between the homes (direct again)"; done
  wait_until 30 "Local NodePort preserves the host source over the direct route" local_node_port_traffic
  after=$(relayed_bytes)
  ((after == before)) || fail "still relaying after the direct path came back ($before -> $after bytes)"
}

phase_corpus() {
  log "5. compat corpus M1 + M2 across the NATs"
  local self="$HERE/nat-e2e.sh"
  (
    cd "$ROOT"
    KUBECONFIG="$KCFG" COMPAT_NODE_KILL="$VM kill" COMPAT_NODE_START="$VM start" \
      COMPAT_PATH_BLOCK="$self block" COMPAT_PATH_UNBLOCK="$self unblock" \
      compat/run.sh --tiers M1,M2 --target litek8s-nat
  ) 2>&1 | tee "$STATE/corpus.log" >&2
  grep -E '^M[12] +[a-z_]+ +pass' "$STATE/corpus.log" >/dev/null || fail "no compat case ran (see $STATE/corpus.log)"
  if grep -E '^M[12] +[a-z_]+ +(fail|timeout)' "$STATE/corpus.log" >&2; then fail "compat cases failed (see $STATE/corpus.log)"; fi
}

home_ip_is() {
  [[ "$(k get node "$1" -o 'jsonpath={.status.addresses[?(@.type=="InternalIP")].address}')" == "$2" ]]
}

advertise_home_ip() {
  units "$1" "$2" | r "$1" 'sudo tee /etc/systemd/system/litek8s-agent.service >/dev/null'
  r "$1" 'sudo systemctl daemon-reload && sudo systemctl restart litek8s-agent'
  wait_until 90 "$1 advertises $2" home_ip_is "$1" "$2"
}

phase_distinct_node_ips() {
  log "6. use distinct node addresses while both homes keep their overlapping NAT networks"
  local n
  for n in "${HOMES[@]}"; do advertise_home_ip "$n" "$(distinct_home_ip "$n")"; done
  cmd_unblock lkn2 lkn3
  cmd_forward lkn3 on
  wait_until 400 "direct route with distinct advertised node addresses" both_direct
  wait_until 30 "Local NodePort preserves the distinct source over the direct route" local_node_port_traffic distinct
  cmd_block lkn2 lkn3
  wait_until 300 "relay route with distinct advertised node addresses" both_relayed
  wait_until 30 "Local NodePort preserves the distinct source over the relay" local_node_port_traffic distinct
  cmd_unblock lkn2 lkn3
  for n in "${HOMES[@]}"; do advertise_home_ip "$n" "$HOME_IP"; done
}

nodes_ready() {
  k get nodes -o json | python3 -c '
import json, sys
nodes = json.load(sys.stdin)["items"]
ready = {node["metadata"]["name"] for node in nodes if any(
    c["type"] == "Ready" and c["status"] == "True"
    for c in node["status"].get("conditions", []))}
sys.exit(len(nodes) != 3 or ready != {"lkn1", "lkn2", "lkn3"})
'
}

cmd_run() {
  local n
  : >"$STATE/results"
  "$VM" key >/dev/null # the base image, once
  "$VM" lanhub-start
  for n in lkn1 lkn2 lkn3; do
    "$VM" up "$n" "$(ssh_port "$n")" "${E2E_MEM:-1536}" 2 "$(lan_ip "$n")" &
  done
  wait
  BIN="$(binary)"
  for n in lkn1 lkn2 lkn3; do install_node "$n" "$BIN" & done
  wait
  start_server
  for n in "${HOMES[@]}"; do start_home "$n"; done
  tunnel
  wait_until 180 "3 Ready nodes" nodes_ready
  k get nodes -o wide >&2
  run_phases
  [[ "${E2E_KEEP:-}" == 1 ]] || cmd_down
}

# The phases against the VMs already up (bench/nat-e2e.sh phases).
run_phases() {
  [[ -n "${BIN:-}" ]] || BIN="$(binary)"
  workload
  for p in ${E2E_PHASES:-1 2 3 4 5 6}; do
    case "$p" in
      1) phase_relay ;;
      2) phase_direct ;;
      3) phase_block ;;
      4) phase_unblock ;;
      5) phase_corpus ;;
      6) phase_distinct_node_ips ;;
    esac
  done
  log "PASS"
  cat "$STATE/results" >&2
}

cmd_down() {
  [[ -f "$STATE/tunnel.pid" ]] && { pkill -P "$(cat "$STATE/tunnel.pid")" 2>/dev/null || true; kill "$(cat "$STATE/tunnel.pid")" 2>/dev/null || true; rm -f "$STATE/tunnel.pid"; }
  for n in lkn1 lkn2 lkn3; do "$VM" down "$n" || true; done
  "$VM" lanhub-stop || true
}

case "${1:-run}" in
  run) cmd_run ;;
  down) cmd_down ;;
  block) cmd_block "$2" "$3" ;;
  unblock) cmd_unblock "$2" "$3" ;;
  forward) cmd_forward "$2" "$3" ;;
  tunnel) tunnel ;;
  phases) tunnel; run_phases ;;
  kubeconfig) echo "$KCFG" ;;
  *) sed -n '2,31p' "$0"; exit 2 ;;
esac
