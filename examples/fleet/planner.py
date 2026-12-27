"""Read-only fleet planner. All host facts and credentials stay outside managed clusters."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

PATH = "/apis/fleet.litek8s.dev/v1alpha1/nodeassessments"


def plan(record, operation, generation, target, now, max_age, assess, acknowledge=None):
    """A missing membership is unknown. Only an explicit standalone report is free."""
    if not operation or generation < 1 or max_age < 1:
        raise ValueError("invalid operation, generation or freshness limit")
    if not 0 <= now - record["confirmedAt"] <= max_age or record.get("online") is not True:
        raise ValueError("machine contact is stale or offline")
    membership = record["membership"]
    if membership == "standalone":
        source = None
    elif isinstance(membership, dict) and membership.get("clusterId") and membership.get("nodeUid"):
        source = membership["clusterId"]
    else:
        raise ValueError("reconcile the last confirmed membership first")
    if record.get("activeOperation") not in (None, operation):
        raise ValueError("another operation already holds this machine")
    if target == "standalone":
        target = None
    maintenance = target == "maintenance"
    if not maintenance and target == source:
        raise ValueError("the machine already has that membership")
    report = {"operationId": operation, "generation": generation, "machineId": record["machineId"],
              "inventoryRevision": record["revision"], "source": source, "target": target,
              "assessments": [], "next": "Hold"}
    steps = []
    if target and not maintenance:
        steps.append((target, "Join", None))
    if source:
        steps.append((source, "Maintenance" if maintenance else "Leave", membership["nodeUid"]))
    for cluster, action, uid in steps:
        body = dict(operationId=operation, generation=generation, machineId=record["machineId"],
                    clusterId=cluster, nodeName=record["nodeName"], role="worker",
                    action=action, expectedNodeUid=uid)
        query = dict(body)
        if action != "Join" and acknowledge:
            query["acknowledge"] = acknowledge
        response = assess(cluster, query)
        if (response.get("clusterId") != cluster or response.get("request") != body
                or response.get("preview") is not True or not response.get("reason")
                or response.get("decision") not in {"Accept", "Warn", "Defer", "Refuse"}):
            raise ValueError("stale or mismatched cluster assessment")
        report["assessments"].append(response)
        if response["decision"] != "Accept":
            return report
    if source:
        report["next"] = "RequestDrain"
    elif maintenance:
        report["next"] = "ReviewHostMaintenanceWindow"
    else:
        report["next"] = "RequestEnrollment"
    return report


def client(kubeconfig, contexts):
    def assess(cluster, body):
        if kubeconfig is None:
            raise ValueError("a cluster assessment requires --kubeconfig")
        context = contexts[cluster]
        if not context:
            raise ValueError("empty context")
        result = subprocess.run(["kubectl", "--kubeconfig", str(kubeconfig), "--context", context,
                                 "--request-timeout=15s", "create", "--raw", PATH, "-f", "-"],
                                input=json.dumps(body), text=True, stdout=subprocess.PIPE, check=True, timeout=20)
        return json.loads(result.stdout)
    return assess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inventory", type=Path, help="dated JSON machine record from a trusted inventory adapter")
    parser.add_argument("operation")
    parser.add_argument("generation", type=int)
    parser.add_argument("target", help="destination cluster UID, standalone or maintenance")
    parser.add_argument("--kubeconfig", type=Path, help="required when a cluster must be consulted")
    parser.add_argument("--cluster", action="append", default=[], metavar="UID=CONTEXT")
    parser.add_argument("--max-age", type=int, default=120)
    parser.add_argument("--acknowledge", help="current warning ID for this operation and generation")
    args = parser.parse_args()
    try:
        contexts = dict(pair.split("=", 1) for pair in args.cluster)
        if len(contexts) != len(args.cluster):
            raise ValueError("duplicate cluster mapping")
        config = args.kubeconfig.resolve(strict=True) if args.kubeconfig else None
        result = plan(json.loads(args.inventory.read_text()), args.operation, args.generation, args.target,
                      time.time(), args.max_age, client(config, contexts),
                      args.acknowledge)
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        sys.exit(f"Hold. Cannot confirm the plan. {error}")
    print(json.dumps(result, indent=2))
    return 2 if result["next"] == "Hold" else 0


if __name__ == "__main__":
    sys.exit(main())
