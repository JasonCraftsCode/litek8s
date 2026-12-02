#!/usr/bin/env python3
"""Run and score the Spec 12 workflows on a disposable three-node cluster."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile

from process_group import run_group

HERE = Path(__file__).resolve().parent
CATALOG = HERE / "workflows.json"
KUBERNETES = "v1.33.13"
KUBERNETES_COMMIT = "c029d48d28322ad0369aabdcf8b656fd3195cd30"
HELM = "v3.18.6"
THRESHOLD = 80
BUNDLED_HPA_MODES = {"bundled": "disabled", "bundled-hpa": "builtin"}
BUNDLED_COMPONENTS = {
    "storageBackend": "wal",
    "storageReady": True,
    "podNetwork": "builtin",
    "policyProvider": "builtin",
    "localProvisioner": "enabled",
    "enableCsi": False,
}


def catalog():
    workflows = json.loads(CATALOG.read_text())
    ids = [w["id"] for w in workflows]
    if len(set(ids)) != len(ids) or sum(w["weight"] for w in workflows) != 100:
        raise ValueError("workflow IDs must be unique and weights must sum to 100")
    if any(w["weight"] <= 0 or not w["cases"] for w in workflows):
        raise ValueError("each workflow needs a positive weight and cases")
    return workflows


def command(args, env, timeout=30):
    return subprocess.check_output(args, env=env, text=True, timeout=timeout).strip()


def validate_profile(metadata):
    profile = metadata["profile"]
    versions = metadata["versions"]
    server = versions["serverVersion"]["gitVersion"]
    if versions["clientVersion"]["gitVersion"] != KUBERNETES or metadata["helm"] != HELM:
        raise ValueError(f"expected kubectl {KUBERNETES} and Helm {HELM}")
    if len(metadata["nodes"]) != 3:
        raise ValueError("expected three measured Nodes")
    if profile == "reference":
        if server != KUBERNETES:
            raise ValueError(f"expected upstream Kubernetes {KUBERNETES}, got {server}")
        for component in ("clientVersion", "serverVersion"):
            if versions[component].get("gitCommit") != KUBERNETES_COMMIT:
                raise ValueError(f"reference {component} must use Kubernetes commit {KUBERNETES_COMMIT}")
        for node in metadata["nodes"]:
            if node["kubelet"] != KUBERNETES:
                raise ValueError(f"expected kubelet {KUBERNETES} on reference Node {node['name']}")
        return
    if profile not in BUNDLED_HPA_MODES or not server.endswith("+litek8s"):
        raise ValueError(f"unexpected server {server} for profile {profile}")
    integrations = metadata["integrations"]
    requirements = dict(BUNDLED_COMPONENTS, hpaController=BUNDLED_HPA_MODES[profile])
    for component, expected in requirements.items():
        if integrations.get(component) != expected:
            raise ValueError(f"{profile} {component} must be {expected}, got {integrations.get(component)}")
    if metadata["default_provisioners"] != ["litek8s.dev/local-path"]:
        raise ValueError("bundled coverage requires one default class owned by the local provisioner")
    for node in metadata["nodes"]:
        if not node["runtime"].startswith("crun://") or node["network"] != "builtin/builtin":
            raise ValueError(f"bundled Node {node['name']} must use crun and built-in networking")


def run(args, workflows):
    kubeconfig = args.kubeconfig.resolve(strict=True)
    hook = args.restart_hook.resolve(strict=True)
    if not hook.is_file() or not os.access(hook, os.X_OK):
        raise ValueError("restart hook must be an executable file")
    output = args.output.resolve()
    output.mkdir(parents=True)
    # Helm accepts its own server and context overrides on top of KUBECONFIG.
    env = {key: value for key, value in os.environ.items()
           if not key.startswith("HELM_KUBE") and key != "HELM_DRIVER"}
    # Snapshot the context and inline its certificate files before qualifying
    # the cluster. Every subprocess, including namespace cleanup, uses this copy.
    with tempfile.NamedTemporaryFile(prefix="spec12-kubeconfig-", mode="w") as pinned:
        pinned.write(command([
            "kubectl", "--kubeconfig", str(kubeconfig),
            "config", "view", "--minify", "--raw", "--flatten", "-o", "json",
        ], env))
        pinned.flush()
        env.update(KUBECONFIG=pinned.name, SPEC12_RESTART_HOOK=str(hook))
        return run_pinned(args, workflows, output, hook, env)


def run_pinned(args, workflows, output, hook, env):
    kubectl = ["kubectl", "--request-timeout=10s"]
    versions = json.loads(command([*kubectl, "version", "-o", "json"], env))
    helm = command(["helm", "version", "--template", "{{.Version}}"], env)
    nodes = json.loads(command([*kubectl, "get", "nodes", "-o", "json"], env))["items"]
    ready = [
        {
            "name": node["metadata"]["name"],
            "runtime": node["status"]["nodeInfo"]["containerRuntimeVersion"],
            "kubelet": node["status"]["nodeInfo"]["kubeletVersion"],
        }
        for node in nodes
        if not node["spec"].get("unschedulable")
        and not any(t["effect"] in ("NoSchedule", "NoExecute") for t in node["spec"].get("taints", []))
        and node.get("status", {}).get("nodeInfo", {}).get("operatingSystem") == "linux"
        and any(c["type"] == "Ready" and c["status"] == "True"
                for c in node.get("status", {}).get("conditions", []))
    ]
    if len(nodes) != 3 or len(ready) != 3:
        raise ValueError(f"expected exactly three Ready schedulable nodes, got {len(ready)}")
    release = command(["git", "-C", str(HERE), "rev-parse", "HEAD"], env)
    cases = sorted({case for workflow in workflows for case in workflow["cases"]})
    corpus = output / "corpus"
    argv = [
        str(HERE / "run.sh"), "--tiers", "L2,L3,M1,W1", "--only", ",".join(cases),
        "--target", args.profile, "--out", str(corpus),
    ]
    metadata = {
        "profile": args.profile, "fixture_commit": release, "versions": versions, "helm": helm,
        "nodes": sorted(ready, key=lambda node: node["name"]),
        "command": argv, "restart_hook": str(hook),
        "catalog_sha256": hashlib.sha256(CATALOG.read_bytes()).hexdigest(),
    }
    if args.profile in BUNDLED_HPA_MODES:
        node_networks = {
            node["metadata"]["name"]: node["metadata"].get("annotations", {}).get(
                "litek8s.dev/pod-network-profile", "builtin/builtin"
            )
            for node in nodes
        }
        for node in ready:
            node["network"] = node_networks[node["name"]]
        metadata["integrations"] = json.loads(
            command([*kubectl, "get", "--raw", "/litek8s/v1/integrations"], env)
        )
        classes = json.loads(command([*kubectl, "get", "storageclasses", "-o", "json"], env))
        metadata["default_provisioners"] = [
            sc["provisioner"] for sc in classes["items"]
            if any(sc["metadata"].get("annotations", {}).get(key) == "true" for key in (
                "storageclass.kubernetes.io/is-default-class",
                "storageclass.beta.kubernetes.io/is-default-class",
            ))
        ]
    validate_profile(metadata)
    run_record = output / "run.json"
    run_record.write_text(json.dumps(metadata, indent=2) + "\n")
    # Allow the case supervisor to stop its session and request namespace
    # deletion while the pinned credentials are still available.
    returncode = run_group(argv, env=env, grace=8)
    if returncode:
        raise subprocess.CalledProcessError(returncode, argv)
    metadata["results_sha256"] = hashlib.sha256((corpus / "results.jsonl").read_bytes()).hexdigest()
    run_record.write_text(json.dumps(metadata, indent=2) + "\n")
    report, passed = score_run(output, workflows)
    (output / "coverage.md").write_text(report)
    print(report, end="")
    return passed


def score_run(output, workflows):
    metadata = json.loads((output / "run.json").read_text())
    validate_profile(metadata)
    if hashlib.sha256(CATALOG.read_bytes()).hexdigest() != metadata.get("catalog_sha256"):
        raise ValueError(f"catalog differs from the measured catalog in {output / 'run.json'}")
    results = (output / "corpus" / "results.jsonl").read_bytes()
    if hashlib.sha256(results).hexdigest() != metadata.get("results_sha256"):
        raise ValueError(f"missing or mismatched results checksum in {output / 'run.json'}")
    return score(results.decode(), metadata["profile"], workflows)


def score(results, profile, workflows):
    case_results = {}
    for line in results.splitlines():
        entry = json.loads(line)
        case = entry["id"]
        if case in case_results or entry["status"] not in ("pass", "fail", "timeout"):
            raise ValueError(f"invalid or duplicate case result for {case}")
        case_results[case] = entry["status"]
    missing = {case for w in workflows for case in w["cases"]} - case_results.keys()
    if missing:
        raise ValueError(f"incomplete run, missing cases: {', '.join(sorted(missing))}")

    earned = 0
    missed_required = []
    rows = []
    for workflow in workflows:
        misses = [
            f"`{case}` ({case_results[case]})"
            for case in workflow["cases"]
            if case_results[case] != "pass"
        ]
        points = 0 if misses else workflow["weight"]
        earned += points
        if misses and workflow["required"]:
            missed_required.append(workflow["name"])
        rows.append(
            f"| {workflow['name']} | {points}/{workflow['weight']} | "
            f"{'yes' if workflow['required'] else 'no'} | {', '.join(misses) or 'pass'} |"
        )
    minimum = THRESHOLD if profile in BUNDLED_HPA_MODES else 100
    passed = not missed_required and earned >= minimum
    report = [
        f"# Spec 12 {profile} workflow coverage", "",
        f"**{earned}/100 ({earned}%)** · gate {'passed' if passed else 'failed'}", "",
        "| Workflow | Earned | Required | Result |", "| --- | ---: | --- | --- |", *rows, "",
    ]
    if missed_required:
        report.extend(["Required workflows that failed: " + ", ".join(missed_required) + ".", ""])
    return "\n".join(report), passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    run_args = subs.add_parser("run", help="run the complete suite and record its score")
    run_args.add_argument("--kubeconfig", type=Path, required=True)
    run_args.add_argument("--restart-hook", type=Path, required=True)
    run_args.add_argument("--output", type=Path, required=True, help="new artifacts directory")
    run_args.add_argument("--profile", choices=(*BUNDLED_HPA_MODES, "reference"), required=True)
    score_args = subs.add_parser("score", help="rescore a retained complete corpus run")
    score_args.add_argument("output", type=Path, help="retained run directory containing run.json")

    args = parser.parse_args()
    signal.signal(signal.SIGTERM, terminate)
    try:
        workflows = catalog()
        if args.action == "run":
            passed = run(args, workflows)
        else:
            report, passed = score_run(args.output, workflows)
            print(report, end="")
    except (KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(2, f"{parser.prog}: {exc}\n")
    return 0 if passed else 1


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    raise SystemExit(main())
