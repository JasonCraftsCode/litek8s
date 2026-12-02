#!/usr/bin/env bash
# Render the pinned published deployment without contacting a Kubernetes cluster.
set -euo pipefail

fixture=$(cd -- "$(dirname -- "$0")" && pwd)
staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT
curl -fsSL --max-time 60 -o "$staging/ccm.yaml" \
    https://github.com/hetznercloud/hcloud-cloud-controller-manager/releases/download/v1.37.0/ccm.yaml
(
    cd -- "$staging"
    printf '%s\n' '84a762fd3faddfc5c0ddf45b28225eeb7a05c2a04a25ed15cb73abed6ba30b08  ccm.yaml' | shasum -a 256 -c >&2
)
cp -- "$fixture/kustomization.yaml" "$staging/"
kubectl kustomize "$staging"
