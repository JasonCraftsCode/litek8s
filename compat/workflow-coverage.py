#!/usr/bin/env python3
"""Run and score the Spec 12 workflows on a disposable three-node cluster."""

import argparse
import json
import os
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent
KUBERNETES = "v1.33.13"
K3S = f"{KUBERNETES}+k3s1"
HELM = "v3.18.6"
THRESHOLD = 80


def catalog():
    workflows = json.loads((HERE / "workflows.json").read_text())
    ids = [w["id"] for w in workflows]
    if len(set(ids)) != len(ids) or sum(w["weight"] for w in workflows) != 100:
        raise ValueError("workflow IDs must be unique and weights must sum to 100")
    if any(w["weight"] <= 0 or not w["cases"] for w in workflows):
        raise ValueError("each workflow needs a positive weight and cases")
    return workflows


def command(args, env, timeout=30):
    return subprocess.check_output(args, env=env, text=True, timeout=timeout).strip()


def run(args, workflows):
    kubeconfig = args.kubeconfig.resolve(strict=True)
    hook = args.restart_hook.resolve(strict=True)
    if not hook.is_file() or not os.access(hook, os.X_OK):
        raise ValueError("restart hook must be an executable file")
    output = args.output.resolve()
    output.mkdir(parents=True)
    env = {
        **os.environ,
        "KUBECONFIG": str(kubeconfig),
        "SPEC12_RESTART_HOOK": str(hook),
    }
    kubectl = ["kubectl", "--request-timeout=10s"]
    versions = json.loads(command([*kubectl, "version", "-o", "json"], env))
    helm = command(["helm", "version", "--template", "{{.Version}}"], env)
    server = versions["serverVersion"]["gitVersion"]
    if versions["clientVersion"]["gitVersion"] != KUBERNETES or helm != HELM:
        raise ValueError(f"expected kubectl {KUBERNETES} and Helm {HELM}")
    if args.profile == "bundled" and "+litek8s" not in server:
        raise ValueError(f"expected a litek8s API server, got {server}")
    if args.profile == "reference" and server not in (KUBERNETES, K3S):
        raise ValueError(f"expected reference {KUBERNETES} or {K3S}, got {server}")
    nodes = json.loads(command([*kubectl, "get", "nodes", "-o", "json"], env))["items"]
    ready = [
        node["metadata"]["name"]
        for node in nodes
        if not node["spec"].get("unschedulable")
        and any(c["type"] == "Ready" and c["status"] == "True"
                for c in node.get("status", {}).get("conditions", []))
    ]
    if len(nodes) != 3 or len(ready) != 3:
        raise ValueError(f"expected exactly three Ready schedulable nodes, got {ready}")
    release = command(["git", "-C", str(HERE), "rev-parse", "HEAD"], env)
    cases = sorted({case for workflow in workflows for case in workflow["cases"]})
    corpus = output / "corpus"
    argv = [
        str(HERE / "run.sh"), "--tiers", "L2,L3,M1,W1", "--only", ",".join(cases),
        "--target", args.profile, "--out", str(corpus),
    ]
    metadata = {
        "profile": args.profile, "fixture_commit": release, "versions": versions, "helm": helm,
        "nodes": sorted(ready), "command": argv, "restart_hook": str(hook),
    }
    if args.profile == "bundled":
        metadata["integrations"] = json.loads(
            command([*kubectl, "get", "--raw", "/litek8s/v1/integrations"], env)
        )
    (output / "run.json").write_text(json.dumps(metadata, indent=2) + "\n")
    subprocess.run(argv, env=env, check=True)
    report, passed = score(corpus / "results.jsonl", args.profile, workflows)
    (output / "coverage.md").write_text(report)
    print(report, end="")
    return passed


def score(results, profile, workflows):
    case_results = {}
    for line in results.read_text().splitlines():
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
    passed = not missed_required and earned >= (THRESHOLD if profile == "bundled" else 100)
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
    score_args = subs.add_parser("score", help="rescore a retained complete corpus run")
    score_args.add_argument("results", type=Path)
    for args_parser in (run_args, score_args):
        args_parser.add_argument("--profile", choices=("bundled", "reference"), required=True)

    args = parser.parse_args()
    try:
        workflows = catalog()
        if args.action == "run":
            passed = run(args, workflows)
        else:
            report, passed = score(args.results, args.profile, workflows)
            print(report, end="")
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(2, f"{parser.prog}: {exc}\n")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
