"""Render an approved promotion of one pinned image in a Git-held Deployment."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import time

IMAGE = re.compile(r"[a-z0-9.-]+(?::[0-9]+)?/[a-z0-9._/-]+@sha256:[a-f0-9]{64}")
ANNOTATION = "delivery.litek8s.dev/"


def proposal(raw, target, build, grant, now):
    # Grant and build are inputs from separate trusted verifiers, never the build Job.
    scope = {key: build[key] for key in ("buildId", "source", "image", "sbom")}
    if (build["verified"] is not True or build["rollout"] != "Healthy" or not build["buildId"]
            or not IMAGE.fullmatch(build["image"]) or not re.fullmatch("[0-9a-f]{40}", build["source"])
            or not re.fullmatch("sha256:[a-f0-9]{64}", build["sbom"])):
        raise ValueError("incomplete build or rollout evidence")
    if (grant["artifact"] != scope or grant["target"] != target or grant["approved"] is not True
            or not grant["issued"] <= now < grant["expires"]):
        raise ValueError("approval scope or lifetime mismatch")
    document = json.loads(raw)
    meta = document["metadata"]
    if (document["apiVersion"] != "apps/v1" or document["kind"] != "Deployment"
            or meta["namespace"] != target["namespace"] or meta["name"] != target["deployment"]
            or not target["environment"]):
        raise ValueError("unexpected target")
    containers = document["spec"]["template"]["spec"]["containers"]
    container, = [c for c in containers if c["name"] == target["container"]]
    if not IMAGE.fullmatch(container["image"]):
        raise ValueError("rollback requires a previous digest")
    annotations = meta.setdefault("annotations", {})
    stamp = {ANNOTATION + k: v for k, v in scope.items()}
    if annotations.get(ANNOTATION + "buildId") == build["buildId"]:
        if all(annotations.get(k) == v for k, v in stamp.items()) and container["image"] == build["image"]:
            return raw
        raise ValueError("conflicting replay")
    if hashlib.sha256(raw).hexdigest() != grant["previousSha256"]:
        raise ValueError("the approved Git input changed")
    container["image"] = build["image"]
    annotations.update(stamp)
    return (json.dumps(document, indent=2) + "\n").encode()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("deployment", "target", "build", "grant", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    result = proposal(args.deployment.read_bytes(), json.loads(args.target.read_bytes()),
                      json.loads(args.build.read_bytes()), json.loads(args.grant.read_bytes()), time.time())
    with args.output.open("xb") as stream:
        stream.write(result)
