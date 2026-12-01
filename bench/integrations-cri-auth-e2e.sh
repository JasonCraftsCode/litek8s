#!/usr/bin/env bash
# Run inside a disposable Ubuntu guest provisioned by integrations-network-node.sh.
# Requires kubectl, openssl, curl, skopeo and apache2-utils. Temporarily restarts
# the fixture's containerd, which reads a dedicated test registry CA.
set -euo pipefail
[[ $EUID == 0 ]]
kubeconfig=${1:?usage: integrations-cri-auth-e2e.sh KUBECONFIG LOCAL_NODE}
node=${2:?local node name is required}
fixture=/var/lib/litek8s-external-network-fixture
config="$fixture/containerd.toml"
address=127.0.0.1:15443
registry_service=litek8s-fixture-private-registry
namespace=external-cri-registry
image="$address/cri-test/busybox:1.36.1"
umask 077
work=$(mktemp -d "$fixture/registry-test.XXXXXX")
namespace_created=false
registry_started=false
runtime_changed=false

k() { kubectl --kubeconfig="$kubeconfig" "$@"; }
cleanup() {
  rc=$?
  set +e
  if "$namespace_created"; then k delete namespace "$namespace" --ignore-not-found --timeout=90s >/dev/null; fi
  if "$runtime_changed"; then
    cp -p "$work/containerd.toml.orig" "$config"
    systemctl restart litek8s-fixture-containerd
  fi
  if "$registry_started"; then systemctl stop "$registry_service"; fi
  rm -rf "$work"
  exit "$rc"
}
trap cleanup EXIT

registry_package=2.8.2+ds1-1ubuntu0.24.04.3
(
  cd "$work"
  apt-get -qq download "docker-registry=$registry_package"
  dpkg-deb -x ./*.deb pkg
)
registry="$work/pkg/usr/bin/docker-registry"
"$registry" --version
skopeo --version
space="$work/certs.d/$address"
install -d -m 0700 "$space"
openssl req -new -newkey rsa:2048 -x509 -nodes -days 1 -subj '/CN=litek8s fixture registry' \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,digitalSignature,keyCertSign' \
  -addext 'extendedKeyUsage=serverAuth' -addext 'subjectAltName=IP:127.0.0.1' \
  -keyout "$work/registry.key" -out "$space/ca.crt" 2>/dev/null
password=$(openssl rand -hex 24)
printf '%s\n' "$password" | htpasswd -Bic "$work/htpasswd" image-tester >/dev/null
cat > "$work/registry.yml" <<EOF
version: 0.1
storage:
  filesystem:
    rootdirectory: $work/storage
http:
  addr: $address
  tls:
    certificate: $space/ca.crt
    key: $work/registry.key
auth:
  htpasswd:
    realm: litek8s-cri-fixture
    path: $work/htpasswd
EOF
systemd-run --quiet --unit="$registry_service" "$registry" serve "$work/registry.yml"
registry_started=true
for _ in $(seq 30); do
  status=$(curl -sS --cacert "$space/ca.crt" -o /dev/null -w '%{http_code}' "https://$address/v2/" 2>/dev/null || true)
  [[ "$status" == 401 ]] && break
  sleep 1
done
[[ "$status" == 401 ]]
printf '%s\n' "$password" | skopeo login --authfile "$work/pull.json" --cert-dir "$space" --username image-tester --password-stdin "$address"
unset password
skopeo copy --dest-authfile "$work/pull.json" --dest-cert-dir "$space" "docker://docker.io/library/busybox:1.36.1" "docker://$image"

cp -p "$config" "$work/containerd.toml.orig"
runtime_changed=true
cat >> "$config" <<EOF

[plugins.'io.containerd.cri.v1.images'.registry]
  config_path = "$work/certs.d"
EOF
systemctl restart litek8s-fixture-containerd
for _ in $(seq 30); do
  [[ -S /run/litek8s-external-network-fixture/containerd.sock ]] && break
  sleep 1
done
k wait --for=condition=Ready "node/$node" --timeout=120s
k create namespace "$namespace"
namespace_created=true

make_pod() {
  local name=$1 pull_secrets=${2:-}
  k -n "$namespace" apply -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: $name}
spec:
  nodeName: $node
  restartPolicy: Never
  $pull_secrets
  containers:
    - name: busybox
      image: $image
      imagePullPolicy: Always
      command: [sh, -c, "echo private-cri-image; sleep 30"]
EOF
}

make_pod no-credentials
for _ in $(seq 60); do
  reason=$(k -n "$namespace" get pod no-credentials -o 'jsonpath={.status.containerStatuses[0].state.waiting.reason}')
  [[ "$reason" == ErrImagePull || "$reason" == ImagePullBackOff ]] && break
  sleep 1
done
[[ "$reason" == ErrImagePull || "$reason" == ImagePullBackOff ]]
message=$(k -n "$namespace" get pod no-credentials -o 'jsonpath={.status.containerStatuses[0].state.waiting.message}')
grep -Eiq '401|unauthorized|authentication required|no basic auth credentials' <<<"$message"
echo "Anonymous pull failed with $reason"
k -n "$namespace" create secret generic registry-auth --type=kubernetes.io/dockerconfigjson --from-file=.dockerconfigjson="$work/pull.json"
make_pod with-credentials 'imagePullSecrets: [{name: registry-auth}]'
k -n "$namespace" wait --for=condition=Ready pod/with-credentials --timeout=120s
k -n "$namespace" logs pod/with-credentials | grep -Fx private-cri-image
echo 'The same image ran after the Pod supplied an imagePullSecret'
