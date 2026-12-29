#!/usr/bin/env python3
"""Audit saved D1–D4 evidence. Simulated D4 receipts are checked for
consistency only. Their ephemeral signer is local to the disposable forge."""
import argparse
import json
import re
import tempfile
from pathlib import Path

import audit
import repository
import stage
import trial
from stage import canonical, require, sha


def digest(value):
    return sha(canonical(value))


def publication(data, challenge, job, report):
    require(data["provider"] == "local-test-forge" and data["live"] is False and data["downstreamCi"] == []
            and data["reviewer"] == "simulated" and data["pullRequests"] == 1
            and len(data["events"]) == 2, "unexpected publication")
    item = challenge["candidate"]
    candidate = challenge["candidateId"]
    previous = None
    approvals = set()
    for index, action in enumerate(("createBranch", "openPullRequest")):
        event = data["events"][index]
        target = {"repository": item["repository"], "base": item["base"], "head": item["head"],
                  "branch": f"refs/heads/agent/{candidate}", "action": action, "candidate": candidate,
                  "branchReceipt": previous}
        operation = digest(["litek8s.actors/disposable-forge-command/v1", item["repository"],
                            item["base"], item["head"], action])
        approval = event["approval"]
        require(re.fullmatch("[0-9a-f]{64}", approval) and approval not in approvals
                and event["response"] == "lost" and event["freshLookupSession"] is True
                and event["intent"] == {"operation": operation, "target": target, "report": digest(report),
                                        "expiresAt": job["expiresAt"], "projectedMicros": index + 1,
                                        "baseBranch": "refs/heads/main", "reviewer": "user/fixture-reviewer",
                                        "downstreamCi": []}, "inconsistent simulated approval")
        approvals.add(approval)
        proof = event["reconciled"]
        require(set(proof) == {"payload", "signature"} and re.fullmatch("[0-9a-f]{128}", proof["signature"])
                and proof["payload"] == {"operation": operation, "approval": approval,
                                         "target": target, "pullRequest": 1 if index else None},
                "inconsistent receipt")
        previous = digest(proof)


def verify(doc, approved, source, host, openssl):
    manifest = doc["manifest"]
    recipe = manifest["recipe"]
    require(doc["siteQualified"] is False and doc["executed"] is True and digest(manifest) == approved == doc["sha256"]
            and source == doc["sourceKey"] and host == doc["supervisorKey"] and host != source,
            "unapproved manifest or issuers")
    result = doc["repository"]
    challenge = result["challenge"]
    run = doc["machine"]
    original = run["assignment"]
    review_pin = manifest.get("reviewSha256")
    repository.validate(challenge, approved, original["issuedAt"], review_pin)
    candidate = challenge["candidate"]
    review = result["review"]
    if review_pin is not None:
        require(review["binding"]["run"] == review_pin, "review not bound to connected export")
    require(result["mode"] == "disposable-kvm" and result["siteQualified"] is False
            and result["projectCodeExecuted"] is False and result["livePublication"] is False
            and result["syntheticRecipeExecuted"] is True and review["binding"]["owner"] == challenge["recipient"]
            and review["binding"]["expiresAt"] == challenge["reviewExpiresAt"]
            and review["binding"]["generation"] + 1 == challenge["generation"]
            and review["editable"] == ["src/lib.rs"] and review["readable"] == ["Cargo.lock","Cargo.toml","src/lib.rs"]
            and digest([candidate["repository"], candidate["base"], review]) == candidate["grant"],
            "review not bound to Git candidate")
    evidence = result["evidence"]
    with tempfile.TemporaryDirectory() as tmp:
        def check(key, domain, proof):
            return audit.verify(Path(tmp), openssl, key, domain, proof)

        release = check(source, repository.DOMAIN, evidence["permission"])
        inputs = check(source, trial.SOURCE_DOMAIN, run["source"])
        machine = check(host, trial.REPORT_DOMAIN, run["report"])
        observation = check(host, trial.OBSERVATION_DOMAIN, run["observation"])
        report = check(host, trial.REPORT_DOMAIN, evidence["report"])
    require(inputs == stage.fixture("pass")[1] and digest(inputs) == recipe["fixtures"]["pass"]
            and release == {"challenge": digest(challenge), "fixture": digest(inputs)}, "unapproved inputs")
    trial.boot_id(["ACTORS-READY", original["attempt"], original["boot"]], original["attempt"], set())
    require(original["candidate"] == digest(inputs) and original["recipient"] == challenge["recipient"]
            and original["generation"] == 1 and original["architecture"] == "x86_64"
            and original["dependencies"] == {"lockfile": inputs["lockfile"], "vendor": inputs["vendor"]}
            and original["limits"] == trial.LIMITS and original["inventory"] == recipe["inventory"]
            and original["runtimeQualification"] == digest(recipe) == evidence["runtime"]
            and re.fullmatch("[0-9a-f]{32}", original["attempt"]) and re.fullmatch("[0-9a-f]{64}", original["image"])
            and all(original[k] == evidence[k] for k in ("issuedAt", "boot", "image", "inventory", "attempt")),
            "wrong machine inputs")
    job = result["assignment"]
    require(job == {**original, "generation": challenge["generation"], "candidate": challenge["candidateId"],
                    "runtimeQualification": approved}
            and job["issuedAt"] <= machine["startedAt"] <= machine["destroyedAt"] < job["expiresAt"]
            and job["expiresAt"] == job["issuedAt"] + trial.LIMITS["seconds"]
            and job["expiresAt"] <= challenge["reviewExpiresAt"], "wrong repository assignment or expiry")
    require(run["report"] == evidence["machineReport"] and machine["boot"] == original["boot"]
            and machine["assignment"] == digest([trial.REPORT_DOMAIN, stage.RECIPE, original])
            and report == {**machine, "assignment": digest([trial.REPORT_DOMAIN, stage.RECIPE, job])}
            and machine["exitCode"] == 0 and machine["cancelled"] is False
            and observation["outcome"] == "passed" and observation["vmExit"] == 0
            and observation["report"] == digest(machine) and observation["authorized"] is True
            and observation["scope"] == "synthetic-only", "changed machine observation")
    require(all(machine[k] is True for k in ("dedicatedMicrovm", "privateScratch", "readOnlyInputs",
                                            "destroyed", "hostLeaseEnforced"))
            and all(machine[k] == 0 for k in ("interfaces", "credentials", "outboundBytes")), "isolation unverified")
    limits = trial.LIMITS
    for key, maximum in [("peakMemoryBytes", limits["memoryMiB"] << 20),
                         ("peakScratchBytes", limits["scratchMiB"] << 20),
                         ("peakProcesses", limits["processes"]), ("outputBytes", limits["outputBytes"]),
                         ("cpuMillis", limits["seconds"] * limits["cpu"] * 1000),
                         ("costMicros", limits["maximumMicros"])]:
        require(type(machine[key]) is int and 0 <= machine[key] <= maximum, "out of bounds")
    require(machine["peakMemoryBytes"] and machine["peakProcesses"] and machine["outputBytes"]
            and machine["costMicros"] + 3 <= review["ceiling_micros"], "missing measurement or exhausted budget")
    publication(result["publication"], challenge, job, evidence["report"])
    return {"verifiedBuild": job["candidate"], "boot": job["boot"], "simulatedReceipts": "structurally-consistent",
            "siteQualified": False, "publicationAuthorized": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--approved", required=True)
    parser.add_argument("--source-key", required=True)
    parser.add_argument("--supervisor-key", required=True)
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    args = parser.parse_args()
    print(json.dumps(verify(audit.read(args.evidence), args.approved, args.source_key,
                            args.supervisor_key, args.openssl), indent=2))
