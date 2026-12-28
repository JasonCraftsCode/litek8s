#!/usr/bin/env python3
"""Check an installed disposable verifier. Only --withdraw-attempt changes a grant."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time

from live import Cluster, JOBS, RUNNER, SYSTEM, require, unique


def control(args, value):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "command.json"
        path.write_text(json.dumps(value))
        output = subprocess.check_output([args.verifier, "control", "--socket", args.socket,
                                          "--request", path], timeout=20)
        return json.loads(output, object_pairs_hook=unique)


def assert_forbidden(cluster, command, admission=False):
    actor = [f"--as=system:serviceaccount:{SYSTEM}:{RUNNER}", "--as-group=system:serviceaccounts",
             "--as-group=system:serviceaccounts:actors-system", "--as-group=system:authenticated"]
    reply = subprocess.run(cluster.cmd + actor + command, timeout=12, capture_output=True, text=True)
    error = reply.stderr.lower()
    require(reply.returncode != 0 and ("forbidden" in error or "denied" in error), "required denial was not observed")
    if admission:
        require("runner.actors.litek8s.dev" in error, "expected a matching admission refusal")


def check(args):
    cluster = Cluster(args)
    actual = cluster.get("namespace", JOBS)["metadata"]["uid"]
    require(actual == args.namespace_uid, "unexpected Job namespace")
    cluster.check_runner()
    snapshot = control(args, {"action": "inspect", "attempt": args.attempt})
    receipt = snapshot["receipt"]
    require(receipt["attempt"] == args.attempt and receipt["clusterUid"] == args.cluster_uid and
            receipt["namespace"] == JOBS and receipt["namespaceUid"] == actual and
            receipt["access"] == "fullControl" and receipt["revision"] > 0 and
            sorted(receipt["verbs"]) == sorted(["get", "list", "watch", "patch", "update", "delete"]),
            "incomplete signed permissions")
    name = receipt["name"]
    job = "agent-" + args.attempt
    require(cluster.get("job", job, "-n", JOBS)["metadata"]["uid"] == receipt["controllerUid"], "Job changed")

    def alive():
        pod = cluster.get("pod", name, "-n", JOBS)
        require(pod["metadata"]["uid"] == receipt["uid"] and pod["status"]["phase"] == "Running" and
                "deletionTimestamp" not in pod["metadata"], "original Pod absent or terminating")

    alive()
    for request in (["get", "pod", name], ["get", "pods"], ["get", "pods", "--field-selector", "metadata.name=" + name]):
        assert_forbidden(cluster, [*request, "-n", JOBS])
    patch = ["patch", "job", job, "-n", JOBS, "--dry-run=server", "--type=merge", "-p",
             '{"metadata":{"annotations":{"actors.litek8s.dev/probe":"denied"}}}']
    assert_forbidden(cluster, patch, admission=True)
    result = {"attempt": args.attempt, "verified": True, "grantRevision": receipt["revision"]}
    if args.withdraw_attempt is not None:
        require(args.withdraw_attempt == args.attempt and snapshot["deadline"] > time.time() + 60,
                "repeat the exact disposable attempt and allow enough time to observe the lease drain")
        pod = {k: receipt[k] for k in ("namespace", "namespaceUid", "clusterUid", "uid", "name")}
        change = {"pod": pod, "access": "none", "owner": snapshot["owner"], "reason": "disposable withdrawal trial",
                  "expectedRevision": receipt["revision"], "includeReplicas": False}
        answer = control(args, {"action": "handoff", "change": change})
        require(answer["publicationCleared"] and not answer["confirmed"] and
                answer["grant"]["revision"] == receipt["revision"] + 1, "withdrawal incomplete")
        time.sleep(11)
        drained = control(args, {"action": "drained", "grant": answer["grant"]})
        require(drained == {"drained": True, "revision": receipt["revision"] + 1},
                "no positive evidence of lease drain")
        history = control(args, {"action": "history"})
        require(any(item["grant"] == answer["grant"] for item in history), "missing durable handoff record")
        assert_forbidden(cluster, patch, admission=True)
        alive()
        result.update(withdrawn=True, leaseDrained=True, handoffConfirmed=False)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True, type=Path)
    parser.add_argument("--context", required=True)
    parser.add_argument("--cluster-uid", required=True)
    parser.add_argument("--namespace-uid", required=True)
    parser.add_argument("--verifier", required=True, type=Path)
    parser.add_argument("--socket", required=True, type=Path)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--withdraw-attempt")
    print(json.dumps(check(parser.parse_args())))
