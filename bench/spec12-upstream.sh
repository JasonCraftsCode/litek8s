#!/usr/bin/env bash
# Upstream Kubernetes reference cluster on three local Ubuntu VMs.
#
#   bench/spec12-upstream.sh up           boot, provision, and print kubeconfig path
#   bench/spec12-upstream.sh agent lk2    restart kubelet on lk1, lk2, or lk3
#   bench/spec12-upstream.sh server       replace the API server's static container
#   bench/spec12-upstream.sh down         shut down the cluster and SSH tunnel
#
# SPEC12_UPSTREAM_PROFILE selects v1.33.13 (default) or v1.37.3.
# BENCH_WORK must be dedicated to this cluster (default: bench/.work/spec12-upstream,
# with a -v1.37.3 suffix for that profile). See node/spec12-upstream/v1.37.3/README.md.
# SPEC12_SSH_BASE (2900): VM SSH ports are base+1 through base+3.
# SPEC12_API_PORT (17443): loopback port of the authenticated Kubernetes API.
# BENCH_LAN_PORT (47800): private LAN switch; VM NICs use switch port+11..13.
set -euo pipefail
umask 077

HERE="$(cd "$(dirname "$0")" && pwd)"
VM="$HERE/vm.sh"
# shellcheck source=spec12-vm-state.sh
source "$HERE/spec12-vm-state.sh"
FIXTURES="$HERE/node/spec12-upstream"
KUBE_VERSION="${SPEC12_UPSTREAM_PROFILE:-v1.33.13}"
DEFAULT_WORK="$HERE/.work/spec12-upstream"
OWNER=reference
PAUSE_IMAGE=registry.k8s.io/pause:3.10
case "$KUBE_VERSION" in
  v1.33.13) ;;
  v1.37.3)
    PROFILE_DIR="$FIXTURES/$KUBE_VERSION"
    DEFAULT_WORK="$DEFAULT_WORK-$KUBE_VERSION"
    OWNER="reference-$KUBE_VERSION"
    PAUSE_IMAGE=registry.k8s.io/pause:3.10.2
    ;;
  *) printf 'Unknown SPEC12_UPSTREAM_PROFILE: %s\n' "$KUBE_VERSION" >&2; exit 2 ;;
esac
export BENCH_WORK="${BENCH_WORK:-$DEFAULT_WORK}"
if [[ "$BENCH_WORK" != /* ]]; then BENCH_WORK="$PWD/$BENCH_WORK"; fi
export BENCH_LAN_PORT="${BENCH_LAN_PORT:-47800}"
SSH_BASE="${SPEC12_SSH_BASE:-2900}"
API_PORT="${SPEC12_API_PORT:-17443}"
STATE="$BENCH_WORK/spec12-upstream"
KUBECONFIG_OUT="$BENCH_WORK/spec12.kubeconfig"
SMOKE_NS=spec12-upstream-smoke
CONTAINERD_VERSION='2.2.1-0ubuntu1~24.04.4' # Ubuntu Noble updates, amd64 and arm64
POD_CIDR=10.244.0.0/16 # Also set in kustomization.yaml; VM LAN is 192.168.77.0/24.
CLUSTER_NAME=spec12-upstream
NODES=(lk1 lk2 lk3)

log() { printf '[spec12-upstream] %s\n' "$*" >&2; }
die() { log "$*"; exit 1; }
lan_ip() { printf '192.168.77.%d\n' "$((10 + $1))"; }
valid_port() { [[ "$1" =~ ^[1-9][0-9]{0,4}$ ]] && (($1 <= $2)); }
k() { kubectl --kubeconfig "$KUBECONFIG_OUT" --request-timeout=15s "$@"; }
smoke() { k -n "$SMOKE_NS" "$@"; }

wait_for() {
  local timeout="$1" what="$2"; shift 2
  local deadline=$((SECONDS + timeout))
  until "$@"; do
    if ((SECONDS >= deadline)); then
      log "Timed out waiting for $what"
      return 1
    fi
    sleep 2
  done
}

wait_all() {
  local pid failed=0
  for pid in "$@"; do wait "$pid" || failed=1; done
  return "$failed"
}

fetch_file() {
  local file="$STATE/$1" url="$2" sha256="$3"
  curl -fsSL --retry 3 --connect-timeout 10 --max-time 120 "$url" -o "$file"
  printf '%s  %s\n' "$sha256" "$file" | shasum -a 256 -c - >&2
}

prepare_addons() {
  mkdir "$STATE/addons"
  cp "$FIXTURES/kustomization.yaml" "$STATE/addons/"
  fetch_file addons/calico.yaml \
    https://raw.githubusercontent.com/projectcalico/calico/v3.30.7/manifests/calico-vxlan.yaml \
    f54d9437d0596895d217db6ad4966d861e5c052cd0f900888e9c5dc2f8b0e606
  fetch_file addons/metrics-server.yaml \
    https://github.com/kubernetes-sigs/metrics-server/releases/download/v0.8.1/components.yaml \
    4a672c4891902573a3ff753cece5de1bf1f55dd053403dfec39df9d1636b7ff1
  fetch_file addons/local-path.yaml \
    https://raw.githubusercontent.com/rancher/local-path-provisioner/v0.0.32/deploy/local-path-storage.yaml \
    1389a68e17a3035b7be0fdada9a9ecc7063cc2e5fee88fcbf9bfd87c0e30a38c
}

host_platform() {
  local os arch
  case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=darwin ;;
    *) return 1 ;;
  esac
  case "$(uname -m)" in
    x86_64) arch=amd64 ;;
    aarch64|arm64) arch=arm64 ;;
    *) return 1 ;;
  esac
  printf '%s-%s\n' "$os" "$arch"
}

prepare_release() {
  local client_platform="$1" guest_arch="$2" target file sha256 url
  mkdir "$STATE/bin" "$STATE/node" "$STATE/addons"
  while read -r target file sha256 url; do
    case "$target" in
      all|"client-$client_platform"|"node-$guest_arch") fetch_file "$file" "$url" "$sha256" ;;
    esac
  done <"$PROFILE_DIR/downloads.tsv"
  chmod 0755 "$STATE/bin/kubectl"
  cp "$PROFILE_DIR/kubeadm-images.tsv" "$STATE/node/"
  cp "$FIXTURES/kustomization.yaml" "$STATE/addons/"
  cp "$PROFILE_DIR/kustomization.yaml" "$STATE/"
  tar -cf "$STATE/node.tar" -C "$STATE/node" .
  # Keep the verified release client first for setup and the shared UID guard.
  export PATH="$STATE/bin:$PATH"
  KUBECONFIG="$KUBECONFIG_OUT" kubectl kustomize "$STATE" >"$STATE/addons.yaml"
}

prepare_node() {
  log "Installing Kubernetes and containerd on $1"
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    "$VM" scp "$1" "$STATE/node.tar" /tmp/spec12-node.tar
  fi
  "$VM" ssh "$1" "sudo bash -s -- $KUBE_VERSION $CONTAINERD_VERSION $PAUSE_IMAGE $1" <<'GUEST'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
kube_version="$1"
containerd_version="$2"
pause_image="$3"
node="$4"
if [[ "$kube_version" == v1.33.13 ]]; then
  kube_package_version="${kube_version#v}-1.1"
  apt-get -q update
  apt-get -qy install ca-certificates curl gpg
  install -d -m 0755 /etc/apt/keyrings
  repo=https://pkgs.k8s.io/core:/stable:/v1.33/deb
  curl -fsSL --retry 3 "$repo/Release.key" | gpg --dearmor -o /etc/apt/keyrings/spec12-kubernetes.gpg
  chmod 0644 /etc/apt/keyrings/spec12-kubernetes.gpg
  printf 'deb [signed-by=/etc/apt/keyrings/spec12-kubernetes.gpg] %s/ /\n' "$repo" \
    >/etc/apt/sources.list.d/spec12-kubernetes.list
  apt-get -q update
  apt-get -qy install "containerd=$containerd_version" "kubeadm=$kube_package_version" \
    "kubelet=$kube_package_version" "kubectl=$kube_package_version" cri-tools=1.33.0-1.1 kubernetes-cni=1.6.0-1.1
else
  bundle=$(mktemp -d)
  trap 'rm -rf "$bundle" /tmp/spec12-node.tar' EXIT
  tar --no-same-owner -xf /tmp/spec12-node.tar -C "$bundle"
  chmod 0755 "$bundle"
  chmod 0644 "$bundle"/*.deb
  apt-get -q update
  apt-get -qy install ca-certificates conntrack iptables "$bundle"/*.deb
  tar --no-same-owner -xzf "$bundle/containerd.tar.gz" -C /usr/local
  install -m 0755 "$bundle/runc" /usr/local/bin/runc
  install -m 0644 "$bundle/containerd.service" /etc/systemd/system/containerd.service
  systemctl daemon-reload
fi

swapoff -a
for module in overlay br_netfilter vxlan; do modprobe "$module"; done
printf '%s\n' overlay br_netfilter vxlan >/etc/modules-load.d/spec12-kubernetes.conf
cat >/etc/sysctl.d/99-spec12-kubernetes.conf <<'EOF'
net.bridge.bridge-nf-call-iptables = 1
net.ipv4.ip_forward = 1
EOF
sysctl -p /etc/sysctl.d/99-spec12-kubernetes.conf

mkdir -p /etc/containerd
cat >/etc/containerd/config.toml <<EOF
version = 3
[plugins.'io.containerd.cri.v1.images'.pinned_images]
  sandbox = '$pause_image'
[plugins.'io.containerd.cri.v1.runtime'.containerd.runtimes.runc]
  runtime_type = 'io.containerd.runc.v2'
[plugins.'io.containerd.cri.v1.runtime'.containerd.runtimes.runc.options]
  SystemdCgroup = true
EOF
cat >/etc/crictl.yaml <<'EOF'
runtime-endpoint: unix:///run/containerd/containerd.sock
image-endpoint: unix:///run/containerd/containerd.sock
timeout: 20
EOF
systemctl enable containerd kubelet
systemctl restart containerd
crictl info >/dev/null
if [[ "$kube_version" == v1.37.3 ]]; then
  lock="$bundle/kubeadm-images.tsv"
  if [[ "$node" == lk1 ]]; then
    kubeadm config images list --kubernetes-version "$kube_version" >"$bundle/kubeadm-images"
    awk '{print $2}' "$lock" | diff -u - "$bundle/kubeadm-images"
  fi
  # Kubeadm uses release tags with IfNotPresent. Assign those tags only to
  # images fetched by digest, including the sandbox image used by containerd.
  while read -r target image digest; do
    if [[ "$target" == control-plane && "$node" != lk1 ]]; then continue; fi
    ref="${image%:*}@$digest"
    timeout 300s crictl pull "$ref"
    ctr --namespace k8s.io images tag "$ref" "$image"
    for _ in $(seq 1 10); do
      if crictl inspecti "$image" >/dev/null 2>&1; then break; fi
      sleep 1
    done
    crictl inspecti "$image" >/dev/null
  done <"$lock"
fi
GUEST
}

init_control_plane() {
  local token="$1" dra_api="" dra_components=""
  if [[ "${SPEC12_ENABLE_DRA:-0}" == 1 ]]; then
    dra_api=$(cat <<'DRA'
  extraArgs:
  - name: feature-gates
    value: DynamicResourceAllocation=true
  - name: runtime-config
    value: resource.k8s.io/v1beta1=true
DRA
)
    dra_components=$(cat <<'DRA'
controllerManager:
  extraArgs:
  - name: feature-gates
    value: DynamicResourceAllocation=true
scheduler:
  extraArgs:
  - name: feature-gates
    value: DynamicResourceAllocation=true
---
apiVersion: kubelet.config.k8s.io/v1beta1
kind: KubeletConfiguration
featureGates:
  DynamicResourceAllocation: true
DRA
)
  fi
  log "Initializing the upstream control plane on lk1"
  "$VM" ssh lk1 'sudo kubeadm init --config /dev/stdin --skip-token-print' >&2 <<EOF
apiVersion: kubeadm.k8s.io/v1beta4
kind: InitConfiguration
bootstrapTokens:
- token: $token
  ttl: 15m
localAPIEndpoint:
  advertiseAddress: $(lan_ip 1)
nodeRegistration:
  name: lk1
  criSocket: unix:///run/containerd/containerd.sock
  taints: []
  kubeletExtraArgs:
  - name: node-ip
    value: $(lan_ip 1)
---
apiVersion: kubeadm.k8s.io/v1beta4
kind: ClusterConfiguration
kubernetesVersion: $KUBE_VERSION
clusterName: $CLUSTER_NAME
controlPlaneEndpoint: $(lan_ip 1):6443
networking:
  podSubnet: $POD_CIDR
apiServer:
  certSANs:
  - 127.0.0.1
$dra_api
$dra_components
EOF
}

join_node() {
  local node="lk$1" ip token="$2" ca_hash="$3"
  ip="$(lan_ip "$1")"
  log "Joining $node over the private LAN"
  "$VM" ssh "$node" 'sudo kubeadm join --config /dev/stdin' >&2 <<EOF
apiVersion: kubeadm.k8s.io/v1beta4
kind: JoinConfiguration
discovery:
  bootstrapToken:
    token: $token
    apiServerEndpoint: $(lan_ip 1):6443
    caCertHashes:
    - sha256:$ca_hash
nodeRegistration:
  name: $node
  criSocket: unix:///run/containerd/containerd.sock
  kubeletExtraArgs:
  - name: node-ip
    value: $ip
EOF
}

start_tunnel() {
  local tunnel_dir ssh_port
  # A short socket path also fits the Unix socket length limit on macOS.
  tunnel_dir="$(mktemp -d /tmp/spec12-ssh.XXXXXX)"
  printf '%s\n' "$tunnel_dir" >"$STATE/tunnel-dir"
  ssh_port="$(cat "$BENCH_WORK/vms/lk1/port")"
  ssh -F /dev/null -fMNT -S "$tunnel_dir/tunnel.sock" -o BatchMode=yes \
    -i "$BENCH_WORK/id_ed25519" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no \
    -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 \
    -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o ExitOnForwardFailure=yes \
    -L "127.0.0.1:$API_PORT:127.0.0.1:6443" -p "$ssh_port" bench@127.0.0.1

  "$VM" ssh lk1 'sudo cat /etc/kubernetes/admin.conf' >"$STATE/admin.conf"
  kubectl --kubeconfig "$STATE/admin.conf" config set-cluster "$CLUSTER_NAME" \
    --server="https://127.0.0.1:$API_PORT" >/dev/null
  mv "$STATE/admin.conf" "$KUBECONFIG_OUT"
}

api_ready() { k get --raw /readyz >/dev/null 2>&1; }

web_response() { smoke exec client -- wget -q -T 3 -O - "$1"; }
web_reachable() { [[ "$(web_response "$1" 2>/dev/null)" == spec12 ]]; }

web_blocked() {
  local output
  if output="$(web_response "$1" 2>&1)"; then return 1; fi
  [[ "$output" == *'timed out'* && "$output" == *'exit code 1'* ]]
}

resource_metrics_ready() {
  k get --raw /apis/metrics.k8s.io/v1beta1/nodes 2>/dev/null | python3 -c '
import json, sys
nodes = {item["metadata"]["name"]: item["usage"] for item in json.load(sys.stdin)["items"]}
sys.exit(not all({"cpu", "memory"} <= nodes.get(name, {}).keys() for name in sys.argv[1:]))
' "${NODES[@]}" 2>/dev/null &&
    k get --raw "/apis/metrics.k8s.io/v1beta1/namespaces/$SMOKE_NS/pods/web" 2>/dev/null | python3 -c '
import json, sys
containers = json.load(sys.stdin)["containers"]
sys.exit(not (containers and all({"cpu", "memory"} <= c["usage"].keys() for c in containers)))
' 2>/dev/null
}

smoke_test() {
  local ip url
  log "Checking cross-node traffic, NetworkPolicy, default storage, and metrics"
  k create namespace "$SMOKE_NS" >&2
  smoke apply -f "$FIXTURES/smoke.yaml" >&2
  smoke --request-timeout=240s wait --for=condition=Ready --timeout=230s pod/web pod/client >&2
  [[ "$(smoke get pvc data -o jsonpath='{.status.phase}:{.spec.storageClassName}')" == Bound:local-path ]] ||
    die 'Smoke PVC did not bind through the default local-path StorageClass'
  ip="$(smoke get pod web -o jsonpath='{.status.podIP}')"
  url="http://$ip:8080/"
  wait_for 60 'cross-node Pod IP traffic' web_reachable "$url"
  wait_for 60 'cross-node Service traffic and DNS' web_reachable "http://web.$SMOKE_NS.svc.cluster.local:8080/"
  smoke apply -f "$FIXTURES/deny.yaml" >&2
  wait_for 60 'Calico ingress deny' web_blocked "$url"
  smoke delete networkpolicy web-deny >&2
  wait_for 60 'cross-node traffic after policy deletion' web_reachable "$url"
  wait_for 120 'CPU and memory metrics from all nodes and the smoke pod' resource_metrics_ready
  k --request-timeout=150s delete namespace "$SMOKE_NS" --timeout=140s >&2
}

cmd_down() {
  # An unowned BENCH_WORK may belong to another VM harness invocation.
  spec12_owns "$BENCH_WORK" "$OWNER" || return 0
  local node failed=0
  spec12_stop_tunnel "$STATE/tunnel-dir" || failed=1
  for node in "${NODES[@]}"; do "$VM" down "$node" || failed=1; done
  "$VM" lanhub-stop || true
  if ((failed == 0)); then
    rm -rf "$KUBECONFIG_OUT" "$STATE" || failed=1
    if ((failed == 0)); then
      rm -f "$BENCH_WORK/spec12-cluster.uid" "$BENCH_WORK/spec12-profile" || failed=1
    fi
  fi
  return "$failed"
}

rollback_up() {
  local status=$?
  if ((status != 0)); then
    if [[ -f "$KUBECONFIG_OUT" ]]; then
      k get nodes -o wide >&2 || true
      k get pods -A -o wide >&2 || true
      smoke get events >&2 || true
    fi
    log 'Startup failed; tearing down the reference cluster'
    cmd_down || log "Cleanup incomplete; run $0 down to retry"
  fi
  return "$status"
}

record_release() {
  k version -o json >"$STATE/versions.json"
  k get nodes -o json >"$STATE/nodes.json"
  python3 - "$STATE" "$KUBE_VERSION" "$1" <<'PY'
import json
import sys
from pathlib import Path

state, version, arch = sys.argv[1:]
commit = "f81a9c5f95912fd97b7c8aa4966301aeae84a253"
versions = json.loads((Path(state) / "versions.json").read_text())
for key in ("clientVersion", "serverVersion"):
    info = versions[key]
    if (info["gitVersion"], info["gitCommit"]) != (version, commit):
        sys.exit(f"Unexpected {key}: {info['gitVersion']} ({info['gitCommit']})")

schedulable = []
nodes = json.loads((Path(state) / "nodes.json").read_text())["items"]
for node in nodes:
    name = node["metadata"]["name"]
    info = node["status"]["nodeInfo"]
    if (info["operatingSystem"], info["architecture"], info["kubeletVersion"]) != ("linux", arch, version):
        sys.exit(f"Unexpected node platform or kubelet version on {name}: {info}")
    ready = any(c["type"] == "Ready" and c["status"] == "True" for c in node["status"]["conditions"])
    if ready and not (node["spec"].get("unschedulable") or node["spec"].get("taints")):
        schedulable.append(name)
if len(schedulable) < 2:
    sys.exit(f"Expected at least two schedulable, untainted Linux nodes, got {schedulable}")
PY
}

cmd_up() {
  local i node memory cpus=2 token ca_hash version client_platform guest_arch
  local pids=()
  valid_port "$SSH_BASE" 65532 || die 'Invalid SPEC12_SSH_BASE'
  valid_port "$API_PORT" 65535 || die 'Invalid SPEC12_API_PORT'
  valid_port "$BENCH_LAN_PORT" 65522 || die 'Invalid BENCH_LAN_PORT'
  ((API_PORT <= SSH_BASE || API_PORT > SSH_BASE + 3)) || die 'API port overlaps the VM SSH ports'
  command -v python3 >/dev/null || die 'python3 is required'
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    [[ "${SPEC12_ENABLE_DRA:-0}" != 1 ]] || die 'Unset SPEC12_ENABLE_DRA to use the v1.37.3 profile with upstream feature defaults'
    client_platform="$(host_platform)" || die 'Unsupported kubectl host platform'
    guest_arch="${BENCH_VM_ARCH:-${client_platform##*-}}"
    [[ "$guest_arch" == amd64 || "$guest_arch" == arm64 ]] || die 'BENCH_VM_ARCH must be amd64 or arm64'
    memory="${SPEC12_VM_MEM:-3072}"
    cpus="${SPEC12_VM_CPUS:-2}"
    [[ "$memory" =~ ^[1-9][0-9]*$ && "$cpus" =~ ^[1-9][0-9]*$ ]] ||
      die 'SPEC12_VM_MEM and SPEC12_VM_CPUS must be positive integers'
  else
    command -v kubectl >/dev/null || die 'kubectl is required'
  fi
  spec12_claim "$BENCH_WORK" "$OWNER"
  trap rollback_up EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  mkdir "$STATE"
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    prepare_release "$client_platform" "$guest_arch"
  else
    prepare_addons
  fi
  for i in 1 2 3; do
    if [[ "$KUBE_VERSION" == v1.33.13 ]]; then
      memory=3072
      if ((i == 1)); then memory=4096; fi
    fi
    # vm.sh shares the base image, key and LAN switch across these VMs.
    "$VM" up "lk$i" "$((SSH_BASE + i))" "$memory" "$cpus" "$(lan_ip "$i")" >&2
  done
  for node in "${NODES[@]}"; do
    prepare_node "$node" >&2 &
    pids+=("$!")
  done
  wait_all "${pids[@]}"
  token="$("$VM" ssh lk1 'kubeadm token generate')"
  [[ "$token" =~ ^[a-z0-9]{6}\.[a-z0-9]{16}$ ]] || die 'Invalid kubeadm bootstrap token'
  init_control_plane "$token"
  ca_hash="$("$VM" ssh lk1 'sudo bash -o pipefail -c "openssl x509 -pubkey -in /etc/kubernetes/pki/ca.crt -noout | openssl pkey -pubin -outform DER | sha256sum"')"
  ca_hash="${ca_hash%% *}"
  [[ "$ca_hash" =~ ^[a-f0-9]{64}$ ]] || die 'Invalid kubeadm CA hash'
  join_node 2 "$token" "$ca_hash" &
  pids=("$!")
  join_node 3 "$token" "$ca_hash" &
  pids+=("$!")
  wait_all "${pids[@]}"
  "$VM" ssh lk1 "sudo kubeadm token delete ${token%%.*}" >&2
  start_tunnel
  wait_for 45 'the Kubernetes API over the SSH tunnel' api_ready
  version="$(k get --raw /version | python3 -c 'import json, sys; print(json.load(sys.stdin)["gitVersion"])')"
  [[ "$version" == "$KUBE_VERSION" ]] || die "Expected $KUBE_VERSION; got $version"

  log 'Installing Calico, Metrics Server, and Local Path Provisioner'
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    k apply --server-side -f "$STATE/addons.yaml" >&2
  else
    k apply --server-side -k "$STATE/addons" >&2
  fi
  k --request-timeout=310s wait --for=condition=Ready --timeout=300s node/lk1 node/lk2 node/lk3 >&2
  k --request-timeout=310s -n kube-system rollout status --timeout=5m daemonset/calico-node >&2
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    k --request-timeout=310s -n kube-system rollout status --timeout=5m daemonset/kube-proxy >&2
    k --request-timeout=310s -n kube-system rollout status --timeout=5m deployment/calico-kube-controllers >&2
  fi
  k --request-timeout=310s -n kube-system rollout status --timeout=5m deployment/coredns >&2
  k --request-timeout=310s -n kube-system rollout status --timeout=5m deployment/metrics-server >&2
  k --request-timeout=310s -n local-path-storage rollout status --timeout=5m deployment/local-path-provisioner >&2
  smoke_test
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    record_release "$guest_arch"
  fi
  spec12_save_uid "$BENCH_WORK" "$KUBECONFIG_OUT"
  k get nodes -o wide >&2
  trap - EXIT INT TERM
  printf '%s\n' "$KUBECONFIG_OUT"
}

kubelet_pid() { "$VM" ssh "$1" 'systemctl show --property=MainPID --value kubelet'; }
node_lease() { k -n kube-node-lease get lease "$1" -o jsonpath='{.spec.renewTime}'; }

lease_renewed() {
  local lease
  lease="$(node_lease "$1" 2>/dev/null)" && [[ -n "$lease" && "$lease" != "$2" ]]
}

cmd_agent() {
  local node="$1" before after lease
  before="$(kubelet_pid "$node")"
  [[ "$before" =~ ^[1-9][0-9]*$ ]] || die "Kubelet is not running on $node"
  "$VM" ssh "$node" 'sudo systemctl restart kubelet'
  after="$(kubelet_pid "$node")"
  [[ "$after" =~ ^[1-9][0-9]*$ && "$after" != "$before" ]] || die "Kubelet PID did not change on $node"
  lease="$(node_lease "$node")"
  wait_for 60 "$node to renew its Lease" lease_renewed "$node" "$lease"
  k --request-timeout=70s wait --for=condition=Ready --timeout=60s "node/$node" >&2
  log "Restarted kubelet on $node ($before to $after)"
}

apiserver_id() { "$VM" ssh lk1 "sudo crictl ps --name '^kube-apiserver\$' --namespace '^kube-system\$' -q"; }

apiserver_replaced() {
  local id
  id="$(apiserver_id 2>/dev/null)" && [[ "$id" =~ ^[a-f0-9]+$ && "$id" != "$1" ]] && api_ready
}

cmd_server() {
  local before state_uid
  before="$(apiserver_id)"
  [[ "$before" =~ ^[a-f0-9]+$ ]] || die 'Expected one running kube-apiserver container on lk1'
  state_uid="$(k get namespace kube-system -o jsonpath='{.metadata.uid}')"
  # The kubelet recreates the static container from its existing manifest.
  # The etcd static Pod, its data directory and the SSH tunnel stay running.
  "$VM" ssh lk1 "sudo crictl stop --timeout 10 $before" >/dev/null
  wait_for 90 'a replacement kube-apiserver container and a ready API' apiserver_replaced "$before"
  [[ -n "$state_uid" && "$(k get namespace kube-system -o jsonpath='{.metadata.uid}')" == "$state_uid" ]] ||
    die 'Control-plane state changed across the API server restart'
  log "Replaced kube-apiserver on lk1 ($before to $(apiserver_id))"
}

require_active_cluster() {
  spec12_owns "$BENCH_WORK" "$OWNER" && [[ -d "$STATE" && -f "$KUBECONFIG_OUT" ]] ||
    die 'Run up first'
  if [[ "$KUBE_VERSION" == v1.37.3 ]]; then
    [[ -x "$STATE/bin/kubectl" ]] || die 'The profile kubectl is missing'
    export PATH="$STATE/bin:$PATH"
  fi
  local active_config="${KUBECONFIG:-$KUBECONFIG_OUT}"
  if [[ ! -f "$active_config" ]] || ! spec12_check_uid "$BENCH_WORK" "$active_config"; then
    die 'The active Kubernetes API does not match the provisioned reference cluster'
  fi
  KUBECONFIG_OUT="$active_config"
}

for node in "${NODES[@]}"; do
  external="BENCH_HOST_$node"
  [[ -z "${!external:-}" ]] || die "$external is set; this reference cluster requires local VMs"
done

# vm.sh passes the key path through a word-split SSH argument list.
[[ ! "$BENCH_WORK" =~ [[:space:]] ]] || die 'BENCH_WORK must be a path without whitespace'
case "${1:-}" in
  up) [[ $# == 1 ]] || die 'Usage: spec12-upstream.sh up'; cmd_up ;;
  down) [[ $# == 1 ]] || die 'Usage: spec12-upstream.sh down'; cmd_down ;;
  agent)
    [[ $# == 2 && "$2" =~ ^lk[123]$ ]] || die 'Usage: spec12-upstream.sh agent lk1|lk2|lk3'
    require_active_cluster
    cmd_agent "$2"
    ;;
  server)
    [[ $# == 1 ]] || die 'Usage: spec12-upstream.sh server'
    require_active_cluster
    cmd_server
    ;;
  *) sed -n '2,14p' "$0" >&2; exit 2 ;;
esac
