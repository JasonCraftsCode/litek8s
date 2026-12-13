#!/usr/bin/env bash
# Check attach and remote terminal resizing against a running CRI fixture.
# Run from the benchmark host with Expect and a local bench/vm.sh guest.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
node=${1:?usage: integrations-cri-stream-e2e.sh GUEST GUEST_KUBECONFIG [NODE]}
kubeconfig=${2:?guest kubeconfig path is required}
pod_node=${3:-$node}
work=${BENCH_WORK:-$here/.work}
namespace=external-cri-streaming
port=$(cat "$work/vms/$node/port")
remote_kubeconfig=$(printf '%q' "$kubeconfig")

k() { "$here/vm.sh" ssh "$node" "sudo kubectl --kubeconfig=$remote_kubeconfig $(printf '%q ' "$@")"; }
k create namespace "$namespace"
trap 'k delete namespace "$namespace" --ignore-not-found --timeout=90s >/dev/null' EXIT
k -n "$namespace" apply -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: terminal}
spec:
  nodeName: $pod_node
  restartPolicy: Never
  containers:
    - name: terminal
      image: docker.io/library/busybox:1.36.1
      stdin: true
      tty: true
      command:
        - sh
        - -c
        - |
          while IFS= read -r command; do
            case "\$command" in
              size) printf 'observed %s\n' "\$(stty size)" ;;
              quit) printf 'attach-ended\n'; exit 0 ;;
              *) printf 'echoed %s\n' "\$command" ;;
            esac
          done
EOF
k -n "$namespace" wait --for=condition=Ready pod/terminal --timeout=90s
k version --client

CRI_TEST_SSH_KEY="$work/id_ed25519" CRI_TEST_SSH_PORT="$port" \
CRI_TEST_ATTACH="sudo kubectl --kubeconfig=$remote_kubeconfig -n $namespace attach -i -t pod/terminal -c terminal" \
expect <<'EXPECT'
set timeout 20
spawn -noecho ssh -tt -i $env(CRI_TEST_SSH_KEY) -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -p $env(CRI_TEST_SSH_PORT) bench@127.0.0.1 $env(CRI_TEST_ATTACH)
stty rows 31 columns 101 < $spawn_out(slave,name)
expect {
    "If you don't see a command prompt" {}
    timeout { puts stderr "kubectl did not start attaching"; exit 1 }
    eof { exit 1 }
}
send -- "probe\r"
expect {
    -re {echoed probe\r*\n} {}
    timeout { puts stderr "timed out waiting for echoed probe"; exit 1 }
    eof { exit 1 }
}
send -- "size\r"
expect {
    -re {observed 31 101\r*\n} {}
    timeout { puts stderr "timed out waiting for observed 31 101"; exit 1 }
    eof { exit 1 }
}
stty rows 43 columns 123 < $spawn_out(slave,name)
after 750
send -- "size\r"
expect {
    -re {observed 43 123\r*\n} {}
    timeout { puts stderr "timed out waiting for observed 43 123"; exit 1 }
    eof { exit 1 }
}
send -- "quit\r"
set finished 0
expect {
    "attach-ended" { set finished 1; exp_continue }
    eof { if {!$finished} { exit 1 } }
    timeout { puts stderr "attachment did not finish"; exit 1 }
}
exit [lindex [wait] 3]
EXPECT
k -n "$namespace" wait --for=jsonpath='{.status.phase}'=Succeeded pod/terminal --timeout=30s
echo 'Verified interactive attach, initial terminal dimensions and remote resize'
