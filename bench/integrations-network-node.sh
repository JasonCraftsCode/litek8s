#!/usr/bin/env bash
# Provision an isolated, disposable Ubuntu Linux node for spec 11 tests.
# Run as root with the node's Pod subnet and the peer node route, if present.
set -euo pipefail

profile=${1:?use cri or crun}
pod_subnet=${2:?node Pod CIDR is required}
peer_subnet=${3:-}
peer_ip=${4:-}
[[ "$profile" == cri || "$profile" == crun ]]
[[ $(uname -s) == Linux && $EUID == 0 && -f /sys/fs/cgroup/cgroup.controllers ]]

case $(uname -m) in
  aarch64) arch=arm64 ;;
  x86_64) arch=amd64 ;;
  *) echo 'unsupported fixture architecture' >&2; exit 1 ;;
esac

containerd_version=2.1.6
cni_version=1.8.0
runc_version=1.3.4
fixture=/var/lib/litek8s-external-network-fixture
install -d -m 0755 "$fixture/bin" "$fixture/cni/bin" "$fixture/cni/net.d"
downloads=$(mktemp -d)
trap 'rm -rf "$downloads"' EXIT
cd "$downloads"

download() { curl --fail --silent --show-error --location --retry 3 --max-time 180 -o "$2" "$1"; }
cni_tar="cni-plugins-linux-$arch-v$cni_version.tgz"
cni_url="https://github.com/containernetworking/plugins/releases/download/v$cni_version/$cni_tar"
download "$cni_url" "$cni_tar"
download "$cni_url.sha256" "$cni_tar.sha256"
sha256sum -c "$cni_tar.sha256"
tar -xf "$cni_tar" -C "$fixture/cni/bin"

cat > "$fixture/cni/net.d/10-litek8s.conflist" <<EOF
{
  "cniVersion": "1.0.0",
  "name": "litek8s-fixture",
  "plugins": [
    {"type":"bridge", "bridge":"lkcni0", "isGateway":true, "hairpinMode":true,
     "ipam":{"type":"host-local", "dataDir":"$fixture/ipam", "subnet":"$pod_subnet", "routes":[{"dst":"0.0.0.0/0"}]}},
    {"type":"portmap", "capabilities":{"portMappings":true}, "snat":true}
  ]
}
EOF

sysctl -q -w net.ipv4.ip_forward=1
if [[ -n "$peer_subnet" ]]; then
  ip route replace "$peer_subnet" via "$peer_ip"
fi
if ! iptables -t nat -C POSTROUTING -s "$pod_subnet" ! -d 10.42.0.0/16 -j MASQUERADE 2>/dev/null; then
  iptables -t nat -A POSTROUTING -s "$pod_subnet" ! -d 10.42.0.0/16 -j MASQUERADE
fi

if [[ "$profile" == cri ]]; then
  containerd_tar="containerd-$containerd_version-linux-$arch.tar.gz"
  containerd_url="https://github.com/containerd/containerd/releases/download/v$containerd_version/$containerd_tar"
  download "$containerd_url" "$containerd_tar"
  download "$containerd_url.sha256sum" "$containerd_tar.sha256sum"
  sha256sum -c "$containerd_tar.sha256sum"
  tar -xf "$containerd_tar" -C "$fixture"

  runc_url="https://github.com/opencontainers/runc/releases/download/v$runc_version"
  download "$runc_url/runc.$arch" "runc.$arch"
  download "$runc_url/runc.sha256sum" runc.sha256sum
  awk -v binary="runc.$arch" '$2 == binary || $2 == "*" binary { print }' runc.sha256sum | sha256sum -c -
  install -m 0755 "runc.$arch" "$fixture/bin/runc"

  cat > "$fixture/containerd.toml" <<EOF
version = 3
root = "$fixture/containerd"
state = "/run/litek8s-external-network-fixture/containerd"

[grpc]
  address = "/run/litek8s-external-network-fixture/containerd.sock"

[plugins.'io.containerd.grpc.v1.cri']
  stream_server_address = "127.0.0.1"
  stream_server_port = "10010"
  enable_tls_streaming = false

[plugins.'io.containerd.cri.v1.images'.pinned_images]
  sandbox = "registry.k8s.io/pause:3.10.1"

[plugins.'io.containerd.cri.v1.runtime'.cni]
  bin_dir = "$fixture/cni/bin"
  conf_dir = "$fixture/cni/net.d"
  max_conf_num = 1

[plugins.'io.containerd.cri.v1.runtime'.containerd.runtimes.runc]
  runtime_type = "io.containerd.runc.v2"

[plugins.'io.containerd.cri.v1.runtime'.containerd.runtimes.runc.options]
  BinaryName = "$fixture/bin/runc"
  SystemdCgroup = true
EOF
  cat > /etc/systemd/system/litek8s-fixture-containerd.service <<EOF
[Unit]
Description=containerd for the litek8s integration fixture
After=network-online.target

[Service]
Environment=PATH=$fixture/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
ExecStart=$fixture/bin/containerd --config $fixture/containerd.toml
Delegate=yes
KillMode=process
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl restart litek8s-fixture-containerd
  "$fixture/bin/containerd" --version
  "$fixture/bin/runc" --version
fi

printf 'CNI plugins v%s with node Pod CIDR %s\n' "$cni_version" "$pod_subnet"
