#!/usr/bin/env bash
# Reproduce one qualification group on the native CPU using disposable guests.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
vm="$here/vm.sh"
fixture="$here/pgo-run.sh"
group=${1:?group required}
pair=${2:?absolute directory with litek8s and litek8s-shim}
out=${3:?new evidence file}
: "${PGO_FIXTURE:?Supply the pinned offline fixture directory}"
: "${BENCH_WORK:?Use a new absolute work directory}"
[[ $BENCH_WORK == /* && ! -e $BENCH_WORK && ! -L $BENCH_WORK ]]
[[ ! -e $out && ! -L $out && -d $(dirname "$out") && $pair == /* && $PGO_FIXTURE == /* ]]
[[ -x $pair/litek8s && -x $pair/litek8s-shim && ${BENCH_VM_FUNCTIONAL_TCG:-0} == 0 ]]
if env | grep '^BENCH_HOST_' >/dev/null; then echo "No attached hosts allowed" >&2;exit 2;fi
training_env=
if [[ -n ${SPEC16_TRAINING_DIR:-} ]]; then
    [[ $group == paced && ${SPEC16_BURSTS:-3} == 6 && $SPEC16_TRAINING_DIR == /* ]]
    mkdir -m 700 "$SPEC16_TRAINING_DIR"
    training_env="-E LLVM_PROFILE_FILE=/var/lib/litek8s/training-%p.profraw"
fi
export BENCH_DISK=8G BENCH_DATA_DISK=8G PGO_VM_MEM=512 PGO_VM_CPUS=1
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64)
        export BENCH_VM_ARCH=arm64
        export BENCH_IMAGE_SHA256=50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e
        cache=resource-images.tar.gz
        etcd=39c7553fcc551dbc5028fcea2ffb705133e0319cb1c36af1290beca2e557f6b7
        etcdctl=5e5491d7213ac626db0d131d343166ca9b00c67373e277fa67f2c320f1a87c02 ;;
    Linux-x86_64)
        [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]] || { echo "Native KVM access required" >&2; exit 2; }
        export BENCH_VM_ARCH=amd64
        export BENCH_IMAGE_SHA256=04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94
        cache=resource-images.tar
        etcd=030b4b2efd1bcc9ab043080c35f7bb68551e962b23efe62e2f2713429bd9e0f2
        etcdctl=18416269c49d0f25624938b0b45d5bd5d3eb980ab92048dc4652c66a4246141e ;;
    *) echo "Expected Apple silicon with HVF or x86_64 Linux with KVM" >&2; exit 2 ;;
esac
export BENCH_LAN_PORT=${BENCH_LAN_PORT:-47851}
export LITEK8S_HOME="$BENCH_WORK/home" DOCKER_HOST=unix:///unused KUBECONFIG=/dev/null
unset DOCKER_CONTEXT
count=1 shape=single
case "$group" in
    hub|relay|move|handoff) count=4 shape=four ;;
    site|pull) count=2 shape=worker ;;
    churn|paced) count=3 shape=all ;;
    monitors)
        : "${PREVIOUS_PAIR:?supply the previous release directory}" "${INTERMEDIATE_PAIR:?supply the intermediate release directory}"
        for release in "$PREVIOUS_PAIR" "$INTERMEDIATE_PAIR";do
            python3 "$here/spec16-fixture.py" check "$release" "$BENCH_VM_ARCH" monitors
        done ;;
    switch)
        : "${PREVIOUS_PAIR:?supply the previous release directory}"
        cmp "$pair/litek8s-shim" "$PREVIOUS_PAIR/litek8s-shim" ;;
    pressure|tenants|traffic|mixed|ingress|grants|gateway|restricted|services) ;;
    *) echo "unknown group" >&2;exit 2 ;;
esac
python3 "$here/spec16-fixture.py" check "$pair" "$BENCH_VM_ARCH" "$group"
mkdir -m700 "$BENCH_WORK"
if [[ -n ${SPEC16_IMAGE_CACHE:-} ]]; then
    [[ $SPEC16_IMAGE_CACHE == /* && -d $SPEC16_IMAGE_CACHE ]]
    ln -s "$SPEC16_IMAGE_CACHE" "$BENCH_WORK/images"
fi
trap '"$fixture" down' EXIT
"$fixture" up "$shape"
"$vm" lanhub-start
send() {
    local n=$1 f
    shift
    for f in "$@";do "$vm" scp "$n" "$f" "core-pgo/${f##*/}";done
}
guest() { "$vm" ssh "$1" "set -eu;cd core-pgo; $2"; }
for ((i=1;i<=count;i++));do
    n=pgo$i
    for f in litek8s litek8s-shim;do
        send "$n" "$pair/$f"
        guest "$n" "echo '$(shasum -a 256 "$pair/$f"|awk '{print $1}')  $f' | sha256sum -c; chmod +x $f; sudo install $f /usr/local/bin"
    done
    send "$n" "$here"/node/{probe,resource-workload,resource-sample,volume-recovery,rollout-health}.py
    guest "$n" 'test "$(nproc)" = 1;test "$(wc -l </proc/swaps)" = 1
        for disk in vda vdb;do test "$(sudo blockdev --getsize64 /dev/$disk)" = 8589934592;done
        ping -W1 -c1 192.168.77.52 >/dev/null || true'
    if [[ $group == relay || $group == hub ]];then
        guest "$n" 'command -v wg || (sudo apt-get update -qq && sudo apt-get install -y --no-install-recommends wireguard-tools)'
    fi
done
result="$BENCH_WORK/result"
case "$group" in
    churn|paced)
        for i in 1 2 3;do
            n=pgo$i
            guest "$n" 'sudo mkdir -p /var/lib/litek8s/home /var/lib/litek8s/node/crun;sudo ln -s "$PWD/images" /var/lib/litek8s/node/crun/images;sudo install -m600 /dev/null /run/join.env'
            if [[ $i == 1 ]];then
                flags=--cluster-init
            else
                flags=--server=https://192.168.77.52:6443
                guest pgo1 "sudo awk '{print \"LITEK8S_TOKEN=\" \$0}' /var/lib/litek8s/api/join-token" |
                    guest "$n" 'sudo tee /run/join.env >/dev/null'
            fi
            guest "$n" "sudo systemd-run --unit=litek8s -p Delegate=yes -p KillMode=process $training_env -p EnvironmentFile=/run/join.env -E LITEK8S_HOME=/var/lib/litek8s/home /usr/local/bin/litek8s apiserver --listen=0.0.0.0:6443 --data-dir=/var/lib/litek8s/api --kubeconfig=/root/litek8s.kubeconfig --runtime=crun --node-name=$n --node-ip=192.168.77.$((51+i)) --node-dir=/var/lib/litek8s/node $flags
                sleep 6;systemctl show litek8s -p MainPID --value|sudo tee /run/capacity.pid;sudo kubectl --kubeconfig=/root/litek8s.kubeconfig --context=litek8s wait --for=condition=Ready node/$n --timeout=45s"
        done
        set -- --disposable-vms "$pair/litek8s" "$result"
        if [[ $group == paced ]]; then set -- --paced --bursts "${SPEC16_BURSTS:-3}" "$@";fi
        python3 "$here/spec16-churn.py" "$@"
        if [[ -n $training_env ]]; then
            for n in pgo1 pgo2 pgo3; do
                # The training build flushes its profile on graceful shutdown.
                # Select only the server, never the runtime or helper processes.
                guest "$n" 'pid=$(cat /run/capacity.pid)
                    sudo systemctl stop litek8s
                    file=/var/lib/litek8s/training-$pid.profraw
                    sudo test -s "$file"
                    sudo cat "$file"' >"$SPEC16_TRAINING_DIR/$n.profraw"
            done
        fi ;;
    pull)
        for n in pgo1 pgo2;do
            send "$n" "$here/node/cold-pull.py"
            guest "$n" 'sudo mkdir -m700 /var/lib/litek8s/cold;sudo mkdir /var/lib/litek8s/cold/home'
        done
        send pgo1 "$here/node/platform-services.py" "$here/../examples/platform/tools/bundle.py" "$PGO_FIXTURE/registry"
        guest pgo1 'chmod +x registry;sudo python3 cold-pull.py --disposable-vm prepare' |
            guest pgo2 'sudo tee /var/lib/litek8s/cold/registry.yaml >/dev/null'
        guest pgo1 'd=/var/lib/litek8s/cold
            sudo systemd-run --unit=distribution "$PWD/registry" serve "$d/tls.yaml"
            sudo systemd-run --unit=litek8s-cold -p Delegate=yes -E LITEK8S_HOME="$d/home" /usr/local/bin/litek8s apiserver --data-dir="$d/api" --listen=0.0.0.0:6443 --tls-san=192.168.77.52 --kubeconfig=/root/litek8s.kubeconfig --node-name=pgo1 --node-dir="$d/node" --node-ip=192.168.77.52 --runtime=crun
            sleep 4; sudo kubectl --kubeconfig=/root/litek8s.kubeconfig --context=litek8s wait --for=condition=Ready node/pgo1 --timeout=45s'
        guest pgo1 "sudo awk '{print \"LITEK8S_TOKEN=\" \$0}' /var/lib/litek8s/cold/api/agent-token" |
            guest pgo2 'sudo install -m600 /dev/null /run/cold.env;sudo tee /run/cold.env >/dev/null'
        guest pgo2 'd=/var/lib/litek8s/cold
            ping -c2 -W1 192.168.77.52 >/dev/null
            sudo systemd-run --unit=litek8s-cold -p Delegate=yes -p EnvironmentFile=/run/cold.env -E LITEK8S_HOME="$d/home" /usr/local/bin/litek8s agent --join=https://192.168.77.52:6443 --node-name=pgo2 --node-dir="$d/node" --node-ip=192.168.77.53 --runtime=crun --registry-config="$d/registry.yaml"'
        guest pgo1 'sleep 4; sudo kubectl --kubeconfig=/root/litek8s.kubeconfig --context=litek8s wait --for=condition=Ready node/pgo2 --timeout=45s'
        for n in pgo1 pgo2;do guest "$n" 'sudo python3 cold-pull.py --disposable-vm before';done
        guest pgo1 'sudo python3 cold-pull.py --disposable-vm probe'
        {
            printf '{"server":'
            guest pgo1 'sudo python3 cold-pull.py --disposable-vm after'
            printf ',"worker":'
            guest pgo2 'sudo python3 cold-pull.py --disposable-vm after'
            printf '}\n'
        } >"$result" ;;
    site)
        for n in pgo1 pgo2;do
            send "$n" "$PGO_FIXTURE"/{etcd,etcdctl}
            guest "$n" "echo '$etcd  etcd'|sha256sum -c
                echo '$etcdctl  etcdctl'|sha256sum -c
                chmod +x etcd etcdctl"
        done
        python3 "$here/spec16-site-recovery.py" --disposable-vms "$result" ;;
    move) python3 "$here/spec16-worker-move.py" --replacement --disposable-vms "$pair" "$result" ;;
    handoff) python3 "$here/spec16-worker-move.py" --handoff --replacement --disposable-vms "$pair" "$result" ;;
    hub) python3 "$here/spec16-relay.py" --disposable-vms --hub "$pair" "$result" ;;
    relay) python3 "$here/spec16-relay.py" --disposable-vms "$pair" "$result" ;;
    monitors)
        send pgo1 "$here/node/oci_monitors.py"
        guest pgo1 'mkdir previous intermediate'
        for f in litek8s litek8s-shim;do
            "$vm" scp pgo1 "$PREVIOUS_PAIR/$f" "core-pgo/previous/$f"
            "$vm" scp pgo1 "$INTERMEDIATE_PAIR/$f" "core-pgo/intermediate/$f"
            guest pgo1 "chmod +x previous/$f intermediate/$f
                echo '$(shasum -a 256 "$PREVIOUS_PAIR/$f"|awk '{print $1}')  previous/$f' | sha256sum -c
                echo '$(shasum -a 256 "$INTERMEDIATE_PAIR/$f"|awk '{print $1}')  intermediate/$f' | sha256sum -c"
        done
        guest pgo1 'sudo python3 oci_monitors.py lifecycle --disposable-vm --images images previous intermediate .' >"$result"
        tail -1 "$result" | python3 -c 'import json,sys; sys.exit(json.load(sys.stdin).get("result") != "passed")' ;;
    pressure)
        send pgo1 "$here/node-pressure-e2e.sh"
        guest pgo1 'chmod +x node-pressure-e2e.sh; sha256sum litek8s; sudo SPEC16_PRESSURE_SECONDS=120 ./node-pressure-e2e.sh "$PWD/litek8s"' >"$result" ;;
    grants)
        send pgo1 "$here/node/image-grants.py"
        guest pgo1 'sudo python3 image-grants.py --disposable-vm' >"$result" ;;
    services)
        send pgo1 "$here/node/platform-services.py" "$here/../examples/platform/tools/bundle.py" "$PGO_FIXTURE"/{registry,bao}
        guest pgo1 'chmod +x registry bao; python3 platform-services.py --disposable-vm litek8s evidence.json'
        guest pgo1 'cat evidence.json' >"$result" ;;
    restricted)
        send pgo1 "$here"/node/{agent_runs,egress}.py
        guest pgo1 "sudo python3 egress.py --disposable-vm \"\$PWD\" \"\$PWD/$cache\" --evidence"
        guest pgo1 'sudo cat revocation.json' >"$result" ;;
    gateway)
        send pgo1 "$here"/node/{shared-gateway,agent_runs,egress}.py "$PGO_FIXTURE/agentgateway"
        guest pgo1 "chmod +x agentgateway;sudo python3 shared-gateway.py --disposable-vm --evidence evidence.json \"\$PWD\" \"\$PWD/$cache\" \"\$PWD/agentgateway\""
        guest pgo1 'sudo cat evidence.json' >"$result" ;;
    switch|tenants|traffic|mixed|ingress)
        options=
        case "$group" in
            switch)
                script=upgrade-resident.py
                guest pgo1 'mkdir candidate previous;cp litek8s litek8s-shim candidate/'
                for f in litek8s litek8s-shim;do
                    "$vm" scp pgo1 "$PREVIOUS_PAIR/$f" "core-pgo/previous/$f"
                    guest pgo1 "sudo install previous/$f /usr/local/bin"
                done ;;
            traffic) script=rollout-traffic.py ;;
            tenants)
                script=tenant-pressure.py
                guest pgo1 'sudo mkdir -p /var/lib/litek8s/node/logs
                    sudo mount -t tmpfs -o size=96m tmpfs /var/lib/litek8s/node/logs' ;;
            mixed) script=rollout-traffic.py; options=--mixed ;;
            ingress) script=private-ingress.py;send pgo1 "$here/../examples/platform/tools/tunnel.py" ;;
        esac
        send pgo1 "$here/node/$script" "$here/node/spec16-rollout.service"
        guest pgo1 'sudo mkdir -p /var/lib/litek8s/home /var/lib/litek8s/node/crun; sudo ln -s "$PWD/images" /var/lib/litek8s/node/crun/images
            sudo install -m644 spec16-rollout.service /etc/systemd/system/litek8s-apiserver.service
            sudo systemctl daemon-reload;sudo systemctl start litek8s-apiserver;sleep 3
            sudo kubectl --kubeconfig=/root/litek8s.kubeconfig --context=litek8s wait --for=condition=Ready node/pgo1 --timeout=45s'
        guest pgo1 "sudo python3 $script --disposable-vm $options" >"$result" ;;
esac
test -s "$result"
(set -C;cat "$result" >"$out")
