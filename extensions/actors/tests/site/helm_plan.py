"""Mandatory private Helm trial. Run explicitly with the pinned binary."""
import argparse
import base64
import copy
import gzip
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/helm"))
import plan  # noqa: E402


def refused(request):
    try:
        plan.plan(request)
    except (ValueError, KeyError):
        return
    raise RuntimeError("unsafe private plan succeeded")


def test(binary, sha256):
    request = {"binary": binary, "sha256": sha256, "release": "west", "namespace": "apps", "records": {}}
    refused(dict(request, sha256="0"*64, action="install"))
    installation = plan.plan(dict(request, action="install"))
    records = request["records"] = installation["records"]
    plan.api.require(plan.plan(dict(request, action="observe")) == {"revision": 1})
    upgrade = {"upgrade": {"chartDigest": plan.CHART_DIGEST,
                           "valuesDigest": plan.api.sha(plan.VALUES.read_bytes())}}
    for bad in ("hooks", "manifest", "metadata", "labels"):
        changed = copy.deepcopy(records)
        slot = changed["sh.helm.release.v1.west.v1"]
        if bad == "metadata":
            changed["west-setting"]["metadata"]["ownerReferences"] = [{"name": "parent"}]
        elif bad == "labels":
            slot["metadata"]["labels"]["name"] = "sibling"
        else:
            release = json.loads(gzip.decompress(base64.b64decode(base64.b64decode(slot["data"]["release"]))))
            if bad == "hooks":
                release["hooks"] = [{"name": "unsafe", "events": ["pre-upgrade"]}]
            else:
                release["manifest"] += "---\nkind: ClusterRole\n"
            raw = gzip.compress(json.dumps(release).encode())
            slot["data"]["release"] = base64.b64encode(base64.b64encode(raw)).decode()
        refused(dict(request, records=changed, action=upgrade))
    refused(dict(request, action={"upgrade": dict(upgrade["upgrade"], chartDigest="0"*64)}))
    for action, value in ((upgrade, "upgrade"), ({"rollback": {"revision": 1}}, "initial")):
        result = plan.plan(dict(request, action=action))
        plan.api.require(result["rendered"]["data"] == {"value": value})
        request["records"] = result["records"]
    plan.api.require(plan.plan(dict(request, action="uninstall"))["records"] == {})
    print("Private Helm rendering, hook, scope, digest and ownership checks passed.")


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    args.add_argument("--binary", required=True)
    args.add_argument("--sha256", required=True)
    test(**vars(args.parse_args()))
