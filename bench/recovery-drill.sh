#!/usr/bin/env bash
# Schedule on a fenced, disposable restore host with no access to source disks.
# PROBE is an operator-owned executable outside the backup, never supplied by it.
set -euo pipefail
umask 077
[[ $# == 5 || $# == 6 ]] || {
    echo "usage: $0 SET KEY_FILE TARGETS_JSON PROBE NEW_OUTPUT [STORAGE_POLICY]" >&2
    exit 2
}
set_dir=$1 key=$2 targets=$3 probe=$4 out=$5
[[ ${FENCED_RESTORE_HOST:-} == yes && -x $probe && ! -e $out ]] || {
    echo "Require FENCED_RESTORE_HOST=yes, executable probe and new output" >&2
    exit 2
}
command -v jq >/dev/null
mkdir -m 700 "$out"
export LITEK8S_HOME="$out/home" KUBECONFIG="$out/kubeconfig" DOCKER_HOST="unix://$out/docker.sock"
unset DOCKER_CONTEXT
args=()
if [[ $# == 6 ]]; then args+=(--encryption-provider-config "$6"); fi
start=$(date +%s)
"${LITEK8S_BIN:-litek8s}" server recovery restore --set "$set_dir" --key-file "$key" \
    --fenced --output "$out/staged" "${args[@]}" > "$out/manifest.json"
# Leave the evidence, stop even after a partial start, fail on a failed stop.
trap '"$probe" stop "$out" >&2' EXIT
"$probe" start "$out" >&2
"$probe" check "$out" > "$out/observed.json"
elapsed=$(( $(date +%s) - start ))
trap - EXIT
"$probe" stop "$out" >&2
jq -ne --argjson elapsed "$elapsed" --slurpfile target "$targets" \
    --slurpfile actual "$out/observed.json" --slurpfile manifest "$out/manifest.json" '
    def count: type == "number" and . >= 0 and . <= 9007199254740991 and floor == .;
    def checksum: type == "string" and test("^[a-f0-9]{64}$");
    $target[0] as $t | $actual[0] as $a |
    if ($target|length) != 1 or ($actual|length) != 1 or
       ([$t.head_write,$t.max_lost_writes,$t.max_seconds,$a.last_write,$elapsed] | all(count) | not)
    then error("invalid recovery evidence") else . end |
    {last_write:$a.last_write, lost_writes:($t.head_write - $a.last_write), elapsed_seconds:$elapsed} |
    .passed = (
        ($t.secret_sha256|checksum) and ($t.data_sha256|checksum) and
        ($t.image_digest | test("^sha256:[a-f0-9]{64}$")) and
        $a.secret_sha256 == $t.secret_sha256 and $a.data_sha256 == $t.data_sha256 and
        $a.pulled_digest == $t.image_digest and $a.http_status == 200 and
        $a.last_write == $manifest[0].last_write and
        .lost_writes >= 0 and .lost_writes <= $t.max_lost_writes and $elapsed <= $t.max_seconds
    )' > "$out/report.json"
cat "$out/report.json"
jq -e '.passed == true' "$out/report.json" >/dev/null
