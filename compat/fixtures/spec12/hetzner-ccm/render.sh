#!/usr/bin/env bash
# Render the pinned published deployment without contacting a Kubernetes cluster.
set -euo pipefail

fixture=$(cd -- "$(dirname -- "$0")" && pwd)
case "${1:-}" in
    '') [[ $# == 0 ]] || exit 2; local_profile=false ;;
    --local) [[ $# == 1 ]] || exit 2; local_profile=true ;;
    *) echo "Usage: $0 [--local]" >&2; exit 2 ;;
esac
staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT
mkdir -- "$staging/base"
curl -fsSL --max-time 60 -o "$staging/base/ccm.yaml" \
    https://github.com/hetznercloud/hcloud-cloud-controller-manager/releases/download/v1.37.0/ccm.yaml
(
    cd -- "$staging/base"
    printf '%s\n' '84a762fd3faddfc5c0ddf45b28225eeb7a05c2a04a25ed15cb73abed6ba30b08  ccm.yaml' | shasum -a 256 -c >&2
)
cp -- "$fixture/kustomization.yaml" "$staging/base/"
if "$local_profile"; then
    cp -R -- "$fixture/local" "$staging/"
    staging_overlay="$staging/local"
else
    staging_overlay="$staging/base"
fi
kubectl kustomize "$staging_overlay"
