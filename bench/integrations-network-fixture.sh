# Shared cluster setup for the two-node integration gates. Source from a Bash driver.
# NODE_A/NODE_B are bench/vm.sh names and A_IP/B_IP are their shared LAN addresses.
profile=${1:?select cri, crun or bundled}
binary=${2:?Linux litek8s executable is required}
node_a=${NODE_A:-cria}
node_b=${NODE_B:-crib}
a_ip=${A_IP:-192.168.77.31}
b_ip=${B_IP:-192.168.77.32}
dir=/var/lib/litek8s-external-network-fixture
state="$dir/test-$profile"
case "$profile" in
  cri)
    runtime_args="--runtime=cri --pod-network=runtime --policy-provider=none --cri-endpoint=unix:///run/litek8s-external-network-fixture/containerd.sock"
    network_profile=runtime/none
    runtime_version_pattern='^containerd://v?2\.1\.6$'
    ;;
  crun)
    runtime_args="--runtime=crun --pod-network=cni --policy-provider=none --cni-config=$dir/cni/net.d/10-litek8s.conflist --cni-bin-dir=$dir/cni/bin"
    network_profile=cni/none
    runtime_version_pattern='^crun://'
    ;;
  bundled)
    runtime_args="--runtime=crun"
    network_profile=builtin/builtin
    runtime_version_pattern='^crun://'
    ;;
  *) echo "unknown runtime fixture profile: $profile" >&2; return 2 ;;
esac
vm() { "$here/vm.sh" "$@"; }
on_a() { vm ssh "$node_a" "$@"; }
on_b() { vm ssh "$node_b" "$@"; }
k_timeout() {
  local duration=$1
  shift
  on_a "sudo timeout --kill-after=5s $duration kubectl --kubeconfig=$state/kubeconfig $(printf '%q ' "$@")"
}
k() { k_timeout 250s "$@"; }
remote_a() { on_a "sudo bash -se"; }
remote_b() { on_b "sudo bash -se"; }
log() { printf '[integration %s] %s\n' "$profile" "$*"; }

start_fixture() {
  on_b "sudo systemctl stop litek8s-fixture-$profile-agent 2>/dev/null || true"
  on_a "sudo systemctl stop litek8s-fixture-$profile-server 2>/dev/null || true"
  for node in "$node_a" "$node_b"; do
    vm scp "$node" "$binary" "/home/bench/litek8s-fixture-$profile"
    vm ssh "$node" "sudo install -d -m 0700 $state && sudo install -m 0755 /home/bench/litek8s-fixture-$profile $state/litek8s"
  done
  remote_a <<EOF
cat > /etc/systemd/system/litek8s-fixture-$profile-server.service <<UNIT
[Service]
Environment=LITEK8S_HOME=$state/home
ExecStart=$state/litek8s apiserver --listen=0.0.0.0:6443 --data-dir=$state/api --kubeconfig=$state/kubeconfig --node-name=$node_a --node-ip=$a_ip --cluster-dns=$a_ip:53 --in-cluster-port=0 $runtime_args
KillMode=process
Delegate=yes
Restart=on-failure
UNIT
systemctl daemon-reload
systemctl restart litek8s-fixture-$profile-server
EOF
  log 'waiting for the local node'
  for _ in $(seq 60); do
    on_a "sudo test -s $state/api/agent-token" && break
    sleep 1
  done
  on_a "sudo test -s $state/api/agent-token"
  {
    printf 'LITEK8S_TOKEN='
    on_a "sudo cat $state/api/agent-token"
    printf '\n'
  } | on_b "sudo sh -c 'umask 077; cat > $state/agent.env'"
  remote_b <<EOF
cat > /etc/systemd/system/litek8s-fixture-$profile-agent.service <<UNIT
[Service]
Environment=LITEK8S_HOME=$state/home
EnvironmentFile=$state/agent.env
ExecStart=$state/litek8s agent --join=https://$a_ip:6443 --node-name=$node_b --node-ip=$b_ip --node-dir=$state/agent $runtime_args
KillMode=process
Delegate=yes
Restart=on-failure
UNIT
systemctl daemon-reload
systemctl restart litek8s-fixture-$profile-agent
EOF
}

wait_fixture() {
  for _ in $(seq 60); do
    if k get "node/$node_b" >/dev/null 2>&1; then break; fi
    sleep 1
  done
  k version
  k wait --for=condition=Ready "node/$node_a" "node/$node_b" --timeout=120s
  for node in "$node_a" "$node_b"; do
    local reported
    reported=$(k get node "$node" -o 'jsonpath={.metadata.annotations.litek8s\.dev/pod-network-profile}')
    [[ "${reported:-builtin/builtin}" == "$network_profile" ]]
  done
  log "both nodes report $network_profile"
}
