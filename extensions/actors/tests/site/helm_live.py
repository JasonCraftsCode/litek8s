#!/usr/bin/env python3
"""Upgrade and roll back only the two-release disposable Helm fixture.

Install the chart, RBAC and VAP separately. The operator supplies an
isolated context, prior UID pins, and a dedicated writer certificate.
No ambient kubeconfig or ambient Helm credentials are used.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from helm_trial import Commands, authority, plan
from live import Cluster, JOBS, RUNNER, SYSTEM, require

NS = "actors-helm-trial"
WRITER = "actor-helm." + NS + ".west"


def permissions(cluster):
    for user, groups in [(WRITER, ["system:authenticated"])] + [
            ("system:serviceaccount:" + SYSTEM + ":" + account,
             ["system:serviceaccounts", "system:serviceaccounts:" + SYSTEM, "system:authenticated"])
            for account in [RUNNER, "actors-coordinator", "actors-connector"]]:
        actor = ["--as=" + user, *["--as-group=" + g for g in groups]]
        for resource in ("secrets", "configmaps"):
            for verb in ("list", "watch", "create", "deletecollection"):
                require(not cluster.query(*actor, "auth", "can-i", verb, resource, "-n", NS, access=True),
                        "unexpected namespace access")
            for release in ("east", "west"):
                name = release + "-setting" if resource == "configmaps" else "sh.helm.release.v1." + release + ".v1"
                for verb in ("get", "delete", "update", "patch"):
                    allowed = user == WRITER and release == "west" and verb != "patch"
                    require(cluster.query(*actor, "auth", "can-i", verb, resource + "/" + name,
                                          "-n", NS, access=True) == allowed, "unexpected named access")


def test(args):
    cluster = Cluster(args)
    url = cluster.query("config", "view", "--minify", "-o", "jsonpath={.clusters[0].cluster.server}")
    require(url.startswith("https://127.0.0.1:"), "expected a disposable localhost API")
    ns = cluster.get("namespace", NS)["metadata"]
    require(ns["uid"] == args.namespace_uid and ns["labels"]["actors.litek8s.dev/trial"] == "helm-v4",
            "missing dedicated trial namespace")
    require(cluster.get("namespace", JOBS)["metadata"]["uid"] == args.runner_uid, "runner namespace replaced")
    require(args.exclusive_fixture == NS and not cluster.get("pod", "-n", NS)["items"], "not an empty test site")
    require(plan.api.sha(args.binary.read_bytes()) == args.sha256, "wrong Helm binary")
    paths = [args.identity, args.ca, args.binary, args.adapter, args.state]
    require(all(p.is_absolute() for p in paths), "absolute paths required")
    permission_probe = [*cluster.cmd, "patch", "configmap", "west-setting", "-n", NS, "--dry-run=server",
                        "--type=merge", "-p", '{"data":{"value":"denied"}}']
    refused = subprocess.run(permission_probe, capture_output=True, text=True, timeout=15)
    require(refused.returncode and "exclusive Helm release handoff" in refused.stderr and WRITER in refused.stderr,
            "missing live admission denial")
    permissions(cluster)

    def get(kind, name):
        return cluster.get(kind, name, "-n", NS)

    def sibling():
        return [get(kind, name)["metadata"]["resourceVersion"] for kind, name in (
            ("secret", "sh.helm.release.v1.east.v1"), ("configmap", "east-setting"))]

    before = sibling()
    anchor = get("secret", "sh.helm.release.v1.west.v1")["metadata"]["uid"]
    initial = get("configmap", "west-setting")
    require(anchor + "." + initial["metadata"]["uid"] == args.installation_uid
            and initial["data"] == {"value": "initial"}, "expected a new west installation")
    target = {"release": "west", "installationUid": args.installation_uid,
              "namespaceUid": args.namespace_uid, "clusterUid": args.cluster_uid}
    root = args.state
    root.mkdir(mode=0o700)
    for role in ("owner", "policy"):
        authority(root, role)
    cli = Commands(root, args.adapter, {
        "api": {"url": url, "ca": str(args.ca), "identity": str(args.identity)},
        "database": str(root / "grants.db"),
        "scope": {"namespace": NS, "runnerNamespace": JOBS, "runnerNamespaceUid": args.runner_uid,
                  "target": target},
        "renderer": {"binary": str(args.binary), "sha256": args.sha256, "helper": str(plan.ROOT / "plan.py")},
        "ownerKeys": str(root / "owner.json"), "policyKeys": str(root / "policy.json"),
        "handoff": str(root / "owner.jwt")})
    cli.actor(1, ok=False)
    cli.grant("readOnly", 1)
    current = 1
    try:
        require(cli.actor(1) == {"release": "west", "revision": 1, "health": "healthy"}, "bad projection")
        cli.actor(1, ok=False, target=dict(target, release="east"))
        cli.actor(1, ok=False, tenant="other")
        cli.handoff(2)
        cli.grant("fullControl", 2)
        current = 2
        upgrade = {"target": target, "operation": "upgrade", "expectedRevision": 1, "grantRevision": 2,
                   "action": {"upgrade": {"chartDigest": plan.CHART_DIGEST,
                                          "valuesDigest": plan.api.sha(plan.VALUES.read_bytes())}}}
        rollback = dict(upgrade, expectedRevision=2, operation="rollback", action={"rollback": {"revision": 1}})
        for change, value in ((upgrade, "upgrade"), (rollback, "initial")):
            cli.issue(change, cli.preview(change))
            seen = get("configmap", "west-setting")
            require(seen["metadata"]["uid"] == initial["metadata"]["uid"] and seen["data"] == {"value": value}
                    and cli.actor(2)["revision"] == change["expectedRevision"] + 1, "unexpected applied revision")
        pending = dict(upgrade, operation="queued", expectedRevision=3, action="uninstall")
        digest = cli.preview(pending)
        cli.grant("readOnly", 3)
        current = 3
        cli.issue(pending, digest, ok=False)
    finally:
        cli.grant("none", current + 1)
    cli.actor(3, ok=False)
    require(before == sibling() and get("configmap", "west-setting") == seen, "unexpected or indirect change")
    permissions(cluster)
    print("Verified live Helm handoff, scoped RBAC, upgrade, rollback and withdrawal on the pinned fixture.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for opt in ("kubeconfig", "ca", "identity", "state", "binary", "adapter"):
        parser.add_argument("--" + opt, required=True, type=Path)
    for opt in ("context", "cluster-uid", "namespace-uid", "runner-uid", "installation-uid",
                "sha256", "exclusive-fixture"):
        parser.add_argument("--" + opt, required=True)
    test(parser.parse_args())
