#!/usr/bin/env bash
# Install a private, mTLS-only etcd quorum on an isolated Spec 12 fixture LAN.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
vm="$here/vm.sh"
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?Requires a dedicated Spec 12 fixture}"
profile=$(spec12_litek8s_profile "$BENCH_WORK")
[[ $profile == etcd || $profile == delegated ]]
for node in lk1 lk2 lk3; do
    attached=BENCH_HOST_$node
    [[ -z ${!attached:-} && -f "$BENCH_WORK/vms/$node/qemu.pid" && ! -e "$BENCH_WORK/vms/$node/target" ]]
done
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
guest=/var/lib/spec12/etcd
version=v3.6.5
case $("$vm" ssh lk1 uname -m) in
    aarch64) arch=arm64; sha=7010161787077b07de29b15b76825ceacbbcedcb77fe2e6832f509be102cab6b ;;
    x86_64) arch=amd64; sha=66bad39ed920f6fc15fd74adcb8bfd38ba9a6412f8c7852d09eb11670e88cac3 ;;
    *) echo 'Unsupported etcd guest architecture' >&2; exit 2 ;;
esac
archive="etcd-$version-linux-$arch"
cd "$scratch"
curl -fsSL --retry 3 --max-time 180 "https://github.com/etcd-io/etcd/releases/download/$version/$archive.tar.gz" -o "$archive.tar.gz"
printf '%s  %s\n' "$sha" "$archive.tar.gz" | shasum -a 256 -c -
tar -xzf "$archive.tar.gz" "$archive/etcd" "$archive/etcdctl"

openssl req -new -newkey rsa:2048 -nodes -x509 -sha256 -days 30 -subj /CN=spec12-etcd-ca -keyout ca.key -out ca.crt 2>/dev/null
issue() {
    local name=$1 usage=$2 ip=${3:-}
    printf 'extendedKeyUsage=%s\n' "$usage" >extensions
    if [[ -n $ip ]]; then printf 'subjectAltName=IP:%s\n' "$ip" >>extensions; fi
    openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$name" -keyout "$name.key" -out "$name.csr" 2>/dev/null
    openssl x509 -req -sha256 -days 30 -in "$name.csr" -CA ca.crt -CAkey ca.key -CAcreateserial \
        -extfile extensions -out "$name.crt" 2>/dev/null
}

issue client clientAuth
peers=lk1=https://192.168.77.81:2380,lk2=https://192.168.77.82:2380,lk3=https://192.168.77.83:2380
for i in 1 2 3; do
    node=lk$i ip=192.168.77.$((80 + i))
    issue "$node" serverAuth,clientAuth "$ip"
    tar --no-xattrs -czf "$node.tar.gz" ca.crt "$node.crt" "$node.key" "$archive/etcd" "$archive/etcdctl"
    "$vm" scp "$node" "$node.tar.gz" /home/bench/spec12-etcd.tar.gz
    "$vm" ssh "$node" "sudo bash -se -- '$guest' '$archive' '$node' '$ip' '$peers'" <<'GUEST'
set -euo pipefail
umask 077
dir=$1 archive=$2 node=$3 ip=$4 peers=$5
install -d -m 0700 "$dir"
tar -xzf /home/bench/spec12-etcd.tar.gz -C "$dir"
rm /home/bench/spec12-etcd.tar.gz
cat >/etc/systemd/system/spec12-etcd.service <<EOF
[Unit]
Wants=network-online.target
After=network-online.target

[Service]
ExecStart=$dir/$archive/etcd --name=$node --data-dir=$dir/data \\
 --listen-client-urls=https://$ip:2379 --advertise-client-urls=https://$ip:2379 \\
 --listen-peer-urls=https://$ip:2380 --initial-advertise-peer-urls=https://$ip:2380 \\
 --initial-cluster=$peers --initial-cluster-state=new --initial-cluster-token=spec12-fixture \\
 --cert-file=$dir/$node.crt --key-file=$dir/$node.key --trusted-ca-file=$dir/ca.crt --client-cert-auth \\
 --peer-cert-file=$dir/$node.crt --peer-key-file=$dir/$node.key --peer-trusted-ca-file=$dir/ca.crt --peer-client-cert-auth
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --now --no-block spec12-etcd
GUEST
done

for file in client.crt client.key; do
    "$vm" scp lk1 "$file" "/home/bench/$file"
    "$vm" ssh lk1 "sudo install -m 0600 '/home/bench/$file' '$guest/$file' && rm '/home/bench/$file'"
done
"$vm" ssh lk1 "sudo bash -se -- '$guest' '$archive'" <<'GUEST'
set -euo pipefail
dir=$1 archive=$2
health() {
    "$dir/$archive/etcdctl" --endpoints=https://192.168.77.81:2379,https://192.168.77.82:2379,https://192.168.77.83:2379 \
        --cacert="$dir/ca.crt" --cert="$dir/client.crt" --key="$dir/client.key" --command-timeout=3s endpoint health
}
for _ in $(seq 30); do
    if health; then exit 0; fi
    sleep 1
done
exit 1
GUEST
