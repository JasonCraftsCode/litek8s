#!/usr/bin/env bash
# Reproduce the isolated ARM64 trial on an Apple Silicon host. Never use a
# connected host as the site. Only synthetic result fields leave the guest.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
archive=${1:?guest tar from review_pod_stage.py}
output=${2:?new evidence file}
[[ -f "$archive" && ! -e "$output" ]]
unset BENCH_HOST_review17
: "${BENCH_WORK:?private scratch with a pinned Ubuntu image under images/}"
[[ ! -e "$BENCH_WORK/vms/review17" ]]
export BENCH_DISK=8G BENCH_DATA_DISK=8G BENCH_VM_ARCH=arm64
export BENCH_IMAGE_SHA256=50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e
bench/vm.sh up review17 51351 512 1
trap 'bench/vm.sh down review17' EXIT
bench/vm.sh scp review17 "$archive" /tmp/fixture.tar
bench/vm.sh ssh review17 'bash -se' <<'GUEST'
[[ "$(hostname)" == review17 && ! -e /fixture && ! -e /state ]]
mkdir pkgs
cd pkgs
source=https://ports.ubuntu.com/ubuntu-ports/pool
for file in universe/c/crun/crun_1.14.1-1_arm64.deb main/y/yajl/libyajl2_2.1.0-5build1_arm64.deb \
    main/n/nftables/{libnftables1,nftables}_1.1.6-1_arm64.deb main/libn/libnftnl/libnftnl11_1.3.1-1_arm64.deb; do
    curl --retry 2 -fsSL -O "$source/$file"
done
sha256sum -c - <<'DIGESTS'
16b5215f56ff1e8143b1af8d6ad390ba7ba61824532078a90679c3c6db78bc8d  crun_1.14.1-1_arm64.deb
9c2756281092b2152b6caeef08262568b1c191f6234e893668a72d9a14c2d690  libnftables1_1.1.6-1_arm64.deb
e4a5df487f49cd366f1d9c25b540fe0a44edfc2d7d468bb827da7f683efa1618  libnftnl11_1.3.1-1_arm64.deb
521e80ea03413dcd29277cd85e42305be3115fead2ce150570290a09d8e13b83  libyajl2_2.1.0-5build1_arm64.deb
369a996dfa7edaa969433c484b0f56a91cb7736881028e7cc4fa72ba5ad70159  nftables_1.1.6-1_arm64.deb
DIGESTS
sudo -n dpkg -i *.deb
echo "127.0.1.1 review17" | sudo -n tee -a /etc/hosts
sudo -n tar --no-same-owner -xf /tmp/fixture.tar -C /
sudo -n touch /run/review17-guest
sudo -n systemd-run --unit=review17 --wait --property=RuntimeMaxSec=600 /bin/bash /fixture/review_pod_guest.sh ||
    { sudo -n tail -n 20 /state/log/setup /state/log/review; exit 1; }
GUEST
bench/vm.sh ssh review17 'sudo -n cat /results/review.json' > "$output"
python3 -IB -m json.tool "$output" >/dev/null
if [[ -n "${ACTORS_REVIEW_EXPORT:-}" ]]; then
    (umask 077; set -C; bench/vm.sh ssh review17 'sudo -n cat /state/private/review.json' > "$ACTORS_REVIEW_EXPORT")
    python3 -IB - "$output" "$ACTORS_REVIEW_EXPORT" <<'PYTHON'
from hashlib import sha256
from pathlib import Path
import json, sys
if sha256(Path(sys.argv[2]).read_bytes()).hexdigest() != json.loads(Path(sys.argv[1]).read_text())["exportSha256"]:
    raise ValueError("review export changed")
PYTHON
fi
