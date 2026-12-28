#!/usr/bin/env bash
# Runs on an isolated, privileged Linux cluster.
set -euo pipefail
usage="usage: $0 KUBECONFIG [--setup-only|--reference-setup-only] [--snapshots]"
KCFG=${1:?$usage}
mode=${2:-}
snapshots=${3:-}
if [[ $# -gt 3 || ( -n "$snapshots" && ( "$snapshots" != --snapshots || -z "$mode" ) ) ]]; then
    echo "$usage" >&2
    exit 2
fi
NS=spec11-csi
DRIVER=hostpath.csi.k8s.io
k() { kubectl --kubeconfig "$KCFG" "$@"; }
ns() { k -n "$NS" "$@"; }
case "$mode" in
    ""|--setup-only)
        k get --raw /litek8s/v1/integrations | jq -e '.enableCsi' >/dev/null
        ;;
    --reference-setup-only)
        k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
        ;;
    *) echo "Unknown fixture mode: $mode" >&2; exit 2 ;;
esac
placement=
if [[ -n ${CSI_DRIVER_NODE:-} ]]; then
    hostname_label=$(k get "node/$CSI_DRIVER_NODE" -o json | jq -er '.metadata.labels["kubernetes.io/hostname"]')
    placement="nodeSelector: {kubernetes.io/hostname: $(jq -Rn --arg name "$hostname_label" '$name')}"
fi
lifecycle_arg=
if [[ -n "$mode" ]]; then lifecycle_arg=', "--check-volume-lifecycle=true"'; fi
driver_endpoint=/csi/csi.sock
driver_data=${CSI_DRIVER_DATA:-/var/lib/litek8s-spec11-csi-data}
[[ $driver_data =~ ^/[a-zA-Z0-9_./-]+$ ]]
resizer=
sidecars=(external-provisioner:v5.2.0 external-attacher:v4.8.0)
if [[ ${CSI_EXPANSION_FIXTURE:-0} == 1 ]]; then
    [[ -n "$mode" && -n ${CSI_DRIVER_NODE:-} ]]
    driver_endpoint=/csi/hostpath.sock
    driver_data=/var/lib/litek8s-spec12-csi-expansion/data
    sidecars+=(external-resizer:v1.13.2)
    resizer='  - name: resizer
    image: registry.k8s.io/sig-storage/csi-resizer:v1.13.2
    args: ["--csi-address=/csi/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}'
fi
k create namespace "$NS" --dry-run=client -o yaml | k apply -f -

# Use the controller sidecars' published permissions and bind both roles
# to the fixture's single ServiceAccount.
for repo in "${sidecars[@]}"; do
    curl -fsSL "https://raw.githubusercontent.com/kubernetes-csi/${repo%:*}/${repo#*:}/deploy/kubernetes/rbac.yaml" \
        | k create --dry-run=client -f - -o json \
        | jq -s '{apiVersion: "v1", kind: "List", items: map(select(.kind == "ClusterRole"))}' \
        | k apply -f -
done
ns create serviceaccount csi --dry-run=client -o yaml | k apply -f -
k create clusterrolebinding spec11-csi-provisioner --clusterrole=external-provisioner-runner --serviceaccount="$NS:csi" --dry-run=client -o yaml | k apply -f -
k create clusterrolebinding spec11-csi-attacher --clusterrole=external-attacher-runner --serviceaccount="$NS:csi" --dry-run=client -o yaml | k apply -f -
if [[ -n "$resizer" ]]; then
    k create clusterrolebinding spec12-csi-resizer --clusterrole=external-resizer-runner --serviceaccount="$NS:csi" --dry-run=client -o yaml | k apply -f -
fi

snapshotter=
if [[ "$snapshots" == --snapshots ]]; then
    upstream=https://raw.githubusercontent.com/kubernetes-csi/external-snapshotter/v8.2.0
    for resource in volumesnapshotclasses volumesnapshotcontents volumesnapshots; do
        crd="${resource}.snapshot.storage.k8s.io"
        curl -fsSL "$upstream/client/config/crd/snapshot.storage.k8s.io_$resource.yaml" | k apply -f -
        k wait "crd/$crd" --for=condition=Established --timeout=60s
    done
    curl -fsSL "$upstream/deploy/kubernetes/csi-snapshotter/rbac-csi-snapshotter.yaml" |
        k create --dry-run=client -f - -o json |
        jq -s '.[] | select(.kind == "ClusterRole") | .metadata.name = "spec11-csi-snapshotter"' |
        k apply -f -
    k create clusterrolebinding spec11-csi-snapshotter --clusterrole=spec11-csi-snapshotter --serviceaccount="$NS:csi" --dry-run=client -o yaml | k apply -f -
    snapshotter=$(cat <<'YAML'
  - name: snapshotter
    image: registry.k8s.io/sig-storage/csi-snapshotter:v8.2.0
    args: ["--csi-address=/csi/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
YAML
)
fi

install_driver() {
ns apply -f - <<YAML
apiVersion: storage.k8s.io/v1
kind: CSIDriver
metadata: {name: $DRIVER}
spec:
  attachRequired: true
  podInfoOnMount: true
  volumeLifecycleModes: [Persistent]
---
apiVersion: v1
kind: Pod
metadata: {name: driver}
spec:
  $placement
  serviceAccountName: csi
  containers:
  - name: hostpath
    image: registry.k8s.io/sig-storage/hostpathplugin:v1.15.0
    args: ["--drivername=$DRIVER", "--endpoint=unix://$driver_endpoint", "--nodeid=\$(NODE_NAME)", "--enable-attach=true"$lifecycle_arg]
    env:
    - name: NODE_NAME
      valueFrom: {fieldRef: {fieldPath: spec.nodeName}}
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
    - {name: pods, mountPath: /var/lib/kubelet/pods, mountPropagation: Bidirectional}
    - {name: plugins, mountPath: /var/lib/kubelet/plugins, mountPropagation: Bidirectional}
    - {name: data, mountPath: /csi-data-dir}
    - {name: dev, mountPath: /dev}
  - name: registrar
    image: registry.k8s.io/sig-storage/csi-node-driver-registrar:v2.13.0
    args: ["--csi-address=/csi/csi.sock", "--kubelet-registration-path=/var/lib/kubelet/plugins/$DRIVER/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
    - {name: registration, mountPath: /registration}
  - name: provisioner
    image: registry.k8s.io/sig-storage/csi-provisioner:v5.2.0
    args: ["--csi-address=/csi/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
  - name: attacher
    image: registry.k8s.io/sig-storage/csi-attacher:v4.8.0
    args: ["--csi-address=/csi/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
$snapshotter
$resizer
  volumes:
  - name: socket
    hostPath: {path: /var/lib/kubelet/plugins/$DRIVER, type: DirectoryOrCreate}
  - name: pods
    hostPath: {path: /var/lib/kubelet/pods, type: DirectoryOrCreate}
  - name: plugins
    hostPath: {path: /var/lib/kubelet/plugins, type: DirectoryOrCreate}
  - name: registration
    hostPath: {path: /var/lib/kubelet/plugins_registry, type: DirectoryOrCreate}
  - name: data
    hostPath: {path: $driver_data, type: DirectoryOrCreate}
  - name: dev
    hostPath: {path: /dev, type: Directory}
YAML
}
install_driver
ns wait pod/driver --for=condition=Ready --timeout=3m
NODE=$(ns get pod driver -o jsonpath='{.spec.nodeName}')
[[ "$NODE" == "${CSI_DRIVER_NODE:-$NODE}" ]]
k wait "csinode/$NODE" --for=create --timeout=90s
k wait "csinode/$NODE" --for="jsonpath={.spec.drivers[?(@.name==\"$DRIVER\")].name}=$DRIVER" --timeout=90s
if [[ ${SPEC18_VERIFY_DEFAULTS:-0} == 1 ]]; then
    k get node "$NODE" -o json | jq -e '.metadata.annotations["litek8s.dev/plugin-capabilities"] | fromjson | .csi' >/dev/null
    ns delete pod driver --wait=true --timeout=90s
    for attempt in {1..90}; do
        if k get csinode -o json | jq -e --arg driver "$DRIVER" 'all(.items[].spec.drivers[]?; .name != $driver)' >/dev/null; then
            break
        fi
        [[ "$attempt" != 90 ]] || { echo "CSI registration was retained" >&2; exit 1; }
        sleep 1
    done
    install_driver
    ns wait pod/driver --for=condition=Ready --timeout=3m
    NODE=$(ns get pod driver -o jsonpath='{.spec.nodeName}')
    k wait "csinode/$NODE" --for="jsonpath={.spec.drivers[?(@.name==\"$DRIVER\")].name}=$DRIVER" --timeout=90s
fi
for policy in Retain Delete; do
    class=spec11-csi
    if [[ "$policy" == Delete ]]; then class=spec11-csi-delete; fi
    k apply -f - <<YAML
apiVersion: storage.k8s.io/v1
kind: StorageClass
metadata: {name: $class}
provisioner: $DRIVER
reclaimPolicy: $policy
volumeBindingMode: WaitForFirstConsumer
allowedTopologies:
- matchLabelExpressions:
  - key: topology.hostpath.csi/node
    values: [$NODE]
YAML
done
if [[ -n "$mode" ]]; then
    echo "CSI hostpath fixture ready on $NODE"
    exit 0
fi

claim() {
    ns apply -f - <<YAML
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: $1}
spec:
  accessModes: [${4:-ReadWriteOnce}]
  storageClassName: ${3:-spec11-csi}
  resources: {requests: {storage: 64Mi}}
  ${2:+volumeName: $2}
YAML
}
create_pod() {
    ns apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  terminationGracePeriodSeconds: 3
  containers:
  - name: data
    image: busybox:1.36.1
    command: [sh, -c, 'sleep 3600']
    volumeMounts:
    - {name: data, mountPath: /data}
  volumes:
  - name: data
    persistentVolumeClaim: {claimName: $2}
YAML
}
pod() {
    create_pod "$@"
    ns wait "pod/$1" --for=condition=Ready --timeout=3m
}
claim dynamic
[[ $(ns get pvc dynamic -o jsonpath='{.status.phase}') == Pending ]]

# Give the real attacher a bad driver Node ID once. The Pod must stay
# unready until the correct attachment succeeds.
dr_index=$(k get "csinode/$NODE" -o json | jq -r --arg d "$DRIVER" '.spec.drivers | to_entries[] | select(.value.name == $d) | .key')
set_node_id() {
    k patch "csinode/$NODE" --type=json -p "[{\"op\":\"replace\",\"path\":\"/spec/drivers/$dr_index/nodeID\",\"value\":\"$1\"}]" >/dev/null
}
set_node_id invalid-fixture-node
trap 'set_node_id "$NODE" || true' EXIT
create_pod writer dynamic
ns wait pvc/dynamic --for=jsonpath='{.status.phase}'=Bound --timeout=90s
PV=$(ns get pvc dynamic -o jsonpath='{.spec.volumeName}')
for _ in $(seq 1 45); do
    attach_error=$(k get volumeattachment -o json | jq -r --arg pv "$PV" \
        '.items[] | select(.spec.source.persistentVolumeName == $pv) | .status.attachError.message // empty')
    if [[ -n "$attach_error" ]]; then break; fi
    sleep 1
done
[[ "$attach_error" == *'Node ID'* ]]
[[ $(ns get pod writer -o jsonpath='{.status.conditions[?(@.type=="Ready")].status}') != True ]]
set_node_id "$NODE"
trap - EXIT
ns wait pod/writer --for=condition=Ready --timeout=3m
k get volumeattachment -o json | jq -e --arg pv "$PV" --arg node "$NODE" \
    'any(.items[]; .spec.source.persistentVolumeName == $pv and .spec.nodeName == $node and .status.attached == true)'
ns exec writer -- sh -c 'echo persisted >/data/proof'
ns delete pod writer --wait=true
pod replacement dynamic
[[ $(ns exec replacement -- cat /data/proof) == persisted ]]
ns delete pod replacement --wait=true
ns delete pvc dynamic --wait=true
k wait "pv/$PV" --for=jsonpath='{.status.phase}'=Released --timeout=90s

# Rebind the retained physical volume using a statically specified PV.
k get "pv/$PV" -o json | jq '{
    apiVersion, kind, metadata: {name: "spec11-csi-static"}, spec: (.spec | del(.claimRef))
}' | k apply -f -
claim static spec11-csi-static
pod reader static
[[ $(ns exec reader -- cat /data/proof) == persisted ]]
ns delete pod reader --wait=true
ns delete pvc static --wait=true
k wait pv/spec11-csi-static --for=jsonpath='{.status.phase}'=Released --timeout=90s

claim discard "" spec11-csi-delete
pod discard discard
delete_pv=$(ns get pvc discard -o jsonpath='{.spec.volumeName}')
ns delete pod discard --force --grace-period=0 --wait=true
ns delete pvc discard --wait=true
k wait "pv/$delete_pv" --for=delete --timeout=90s

claim exclusive "" spec11-csi-delete ReadWriteOncePod
for name in exclusive-first exclusive-second; do
    placement=
    if [[ "$name" == exclusive-second ]]; then placement="nodeName: $NODE"; fi
    ns apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $name}
spec:
  $placement
  restartPolicy: Never
  terminationGracePeriodSeconds: 2
  containers:
  - name: data
    image: busybox:1.36.1
    command: [sh, -ec]
    args:
    - |
      if [ "$name" = exclusive-first ]; then
        echo exclusive >/data/proof
        until test -f /tmp/finish; do sleep 1; done
      else
        test "\$(cat /data/proof)" = exclusive
        sleep 3600
      fi
    volumeMounts: [{name: data, mountPath: /data}]
  volumes:
  - name: data
    persistentVolumeClaim: {claimName: exclusive}
YAML
    if [[ "$name" == exclusive-first ]]; then
        ns wait pod/exclusive-first --for=condition=Ready --timeout=3m
    fi
done
if ns wait pod/exclusive-second --for=condition=Ready --timeout=3s >/dev/null 2>&1; then
    echo "ReadWriteOncePod was published to two Pods" >&2
    exit 1
fi
ns exec exclusive-first -- touch /tmp/finish
ns wait pod/exclusive-first --for='jsonpath={.status.phase}=Succeeded' --timeout=45s
ns wait pod/exclusive-second --for=condition=Ready --timeout=90s
[[ $(ns exec exclusive-second -- cat /data/proof) == exclusive ]]
ns delete pod exclusive-first exclusive-second --wait=true
ns delete pvc exclusive --wait=true
echo 'CSI hostpath: registration, topology, attach recovery, replacement, Retain, Delete, static binding and exclusive handoff passed'
