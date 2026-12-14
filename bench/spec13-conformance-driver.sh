#!/usr/bin/env bash
# Run released Linux e2e tools in a dedicated guest on a Spec 12 fixture LAN.
set -euo pipefail
umask 077

if (($# < 1)); then
    echo "Usage: $0 OUTPUT_DIR [compat/conformance.sh options]" >&2
    exit 2
fi
: "${BENCH_WORK:?Set BENCH_WORK to the running Spec 12 fixture directory}"
: "${KUBECONFIG:?Set KUBECONFIG to the fixture kubeconfig}"
: "${BENCH_LAN_PORT:?Set BENCH_LAN_PORT to the fixture LAN hub port}"
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
vm="$here/vm.sh"
fixture_config=$KUBECONFIG
driver=spec13driver
driver_ssh=${SPEC13_DRIVER_SSH_PORT:-28558}
guest=/home/bench/spec13-conformance
output=$1
shift

# shellcheck source=SCRIPTDIR/spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
runner_defaults=()
if profile=$(spec12_litek8s_profile "$BENCH_WORK"); then
    api_ip=192.168.77.81
    runner_defaults=(--nodes 1 --target "$profile" --runtime crun --network-profile bundled-wireguard)
    if [[ $profile == containerd || $profile == delegated ]]; then
        runner_defaults=(--nodes 1 --target "$profile" --runtime containerd --network-profile runtime-cni-no-policy)
    fi
elif spec12_owns "$BENCH_WORK" reference-v1.37.3 || spec12_owns "$BENCH_WORK" reference; then
    api_ip=192.168.77.11
else
    echo "A litek8s or reference Spec 12 fixture must own BENCH_WORK" >&2
    exit 1
fi
spec12_check_uid "$BENCH_WORK" "$fixture_config"
if [[ -n "${BENCH_HOST_spec13driver:-}" || -e "$BENCH_WORK/vms/$driver" ]]; then
    echo "The conformance driver needs a fresh, disposable local VM" >&2
    exit 1
fi

mkdir -- "$output"
output=$(cd "$output" && pwd)
cp "$BENCH_WORK/spec12-profile" "$output/fixture-profile.txt"
if [[ -n $profile && $profile != bundled ]]; then
    kubectl --kubeconfig "$fixture_config" get --raw /litek8s/v1/integrations >"$output/integrations.json"
    kubectl --kubeconfig "$fixture_config" get storageclass -o json >"$output/storage-classes.json"
fi
scratch=$(mktemp -d)
driver_started=0
# shellcheck disable=SC2329 # Invoked by the EXIT trap.
cleanup() {
    local rc=$?
    trap - EXIT
    if [[ "$driver_started" == 1 ]]; then
        "$vm" down "$driver" >>"$output/driver.log" 2>&1 || rc=1
    fi
    rm -rf -- "$scratch"
    exit "$rc"
}
trap 'cleanup' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

kubectl --kubeconfig "$fixture_config" config view --flatten --minify --raw >"$scratch/kubeconfig"
cluster=$(kubectl --kubeconfig "$scratch/kubeconfig" config view -o jsonpath='{.clusters[0].name}')
# The e2e framework can override the server URL and clear tls-server-name.
# Address the API by a DNS name on both fixture certificates.
api_name=kubernetes.default.svc
kubectl --kubeconfig "$scratch/kubeconfig" config set-cluster "$cluster" \
    --server="https://$api_name:6443" --tls-server-name="$api_name" >/dev/null
printf '%s\0' "${runner_defaults[@]}" "$@" --out "$guest/report" >"$scratch/arguments"
tar --no-xattrs -C "$root" -czf "$scratch/runner.tar.gz" compat/conformance.sh compat/conformance_runner.py \
    compat/conformance_summary.py compat/nonconformance.py compat/conformance-data

driver_started=1
BENCH_DATA_DISK=none "$vm" up "$driver" "$driver_ssh" 3072 2 192.168.77.99 >"$output/driver.log" 2>&1
"$vm" ssh "$driver" "umask 077 && mkdir '$guest'"
printf '%s %s\n' "$api_ip" "$api_name" | "$vm" ssh "$driver" 'sudo tee -a /etc/hosts >/dev/null'
for file in runner.tar.gz kubeconfig arguments; do
    "$vm" scp "$driver" "$scratch/$file" "$guest/$file"
done
rc=0
# shellcheck disable=SC2029
"$vm" ssh "$driver" "cd '$guest' && bash -s" >"$output/runner.log" 2>&1 <<'GUEST' || rc=$?
set -euo pipefail
umask 077
export KUBECONFIG="$PWD/kubeconfig"
tar -xzf runner.tar.gz
mapfile -d '' -t options <arguments
compat/conformance.sh "${options[@]}"
GUEST
# shellcheck disable=SC2029
if ! "$vm" ssh "$driver" "tar -C '$guest' -czf - report" >"$output/report.tar.gz" ||
    ! tar -C "$output" -xzf "$output/report.tar.gz"; then
    echo "Could not retrieve the conformance report from the driver VM" >&2
    ((rc != 0)) || rc=1
elif ((rc == 0)); then
    report="$output/report"
    for file in run.json selection.json list-tests.txt summary.md; do
        if [[ ! -s "$report/$file" ]]; then
            echo "Conformance report is missing $file" >&2
            rc=1
        fi
    done
    for phase in parallel serial; do
        if [[ -d "$report/$phase" && ! -s "$report/$phase/e2e.log" ]]; then
            echo "Conformance report is missing $phase/e2e.log" >&2
            rc=1
        fi
    done
    if ((rc == 0)); then
        python3 "$root/compat/conformance_summary.py" "$report" >"$output/verification.log" 2>&1 || rc=$?
    fi
fi
exit "$rc"
