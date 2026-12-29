#!/usr/bin/env bash
set -euo pipefail
[[ "$(hostname)" == review17 && "$(uname -m)" == aarch64 && $EUID == 0 ]]
[[ -f /run/review17-guest && -d /fixture && ! -e /state && ! -e /run/server.pid ]]
mountpoint -q /var/lib/litek8s
cd /fixture
umask 077
mkdir /state /results
sha256sum -c installed.sha256 >/results/verified.log
disk=/var/lib/litek8s/review.disk
[[ ! -e "$disk" ]]
truncate -s 6G "$disk"
head -c 64 /dev/urandom >/run/review.key
cryptsetup luksFormat --batch-mode --type luks2 --pbkdf-memory 32768 --key-file /run/review.key "$disk"
cryptsetup open --key-file /run/review.key "$disk" review17
rm /run/review.key
mkfs.ext4 -q /dev/mapper/review17
mount /dev/mapper/review17 /state
mkdir /state/{home,journal,private,log}
for mod in dummy veth overlay bridge br_netfilter nf_tables; do modprobe "$mod"; done
ip link add guest0 type dummy
ip addr add 192.0.2.2/24 dev guest0
ip link set guest0 up
sysctl -q -w net.ipv4.ip_forward=1 net.bridge.bridge-nf-call-iptables=1
chmod 600 egress.json
cat > /run/review.env <<'ENV'
cd /fixture
export LITEK8S_HOME=/state/home KUBECONFIG=/state/home/kubeconfig DOCKER_HOST=unix:///state/home/unused.sock
export RUST_MIN_STACK=8388608 OPENSSL_CONF=/dev/null PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
export LITEK8S_ACTOR_VERIFIER=/etc/litek8s-actors-verifier/verifier.json LITEK8S_EGRESS_CONFIG=/fixture/egress.json
ENV
source /run/review.env
python3 registry.py >/state/log/registry 2>&1 &
umask 022
/usr/bin/litek8s apiserver --listen 127.0.0.1:6443 --data-dir /state/core --kubeconfig "$KUBECONFIG" \
    --runtime crun --node-name review17 --node-ip 192.0.2.2 --no-wireguard --no-observability >/state/log/server 2>&1 &
echo $! >/run/server.pid
umask 077
# systemd-resolved rewrites its stub. Give this guest a private resolver file.
if [[ -L /etc/resolv.conf ]]; then mv /etc/resolv.conf /run/review17.original; fi
bash setup.sh >/state/log/setup 2>&1
python3 review_pod_trial.py >/state/log/review 2>&1
