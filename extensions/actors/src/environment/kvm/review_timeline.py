#!/usr/bin/env python3
"""Build a redacted timeline from pinned connected and optional paired trial evidence.

The site record is an observer's summary. It contains hashes of verification
events, not the original signed envelopes. This tool grants no permissions.
"""
import argparse
import json
import re
import subprocess
import tempfile
from pathlib import Path

import audit
import audit_repository
from stage import canonical, require, sha


def read_pinned(path, pin, limit):
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(0 < len(data) <= limit and sha(data) == pin, "evidence digest or size mismatch")
    return json.loads(data, object_pairs_hook=audit.unique)


def principal(value):
    require(isinstance(value, str) and value, "missing principal")
    return sha(canonical(["review-timeline/principal/v1", value]))


def count(value):
    require(type(value) is int and 0 <= value < 1 << 63, "invalid count")
    return value


def pin(value):
    require(isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value), "invalid digest")
    return value


def inspect(args):
    # The Rust connector replays discovery and patch validation, then stages
    # an unreferenced commit in a fresh local repository. Discard private diff.
    with tempfile.TemporaryDirectory() as directory:
        result = subprocess.run([
            args.actors.resolve(strict=True), "repository-stage", "--git", args.git.resolve(strict=True),
            "--git-sha256", args.git_sha256, "--review", args.review.resolve(strict=True),
            "--review-sha256", args.review_sha256,
        ], cwd=directory, env={"HOME": directory, "TMPDIR": directory, "LC_ALL": "C"},
            timeout=30, capture_output=True, check=False)
    require(result.returncode == 0 and len(result.stdout) <= 65536, "repository inspection failed")
    inspected = json.loads(result.stdout, object_pairs_hook=audit.unique)
    require(inspected["mode"] == "disposable-inspection" and not inspected["reviewExport"]["authorityImported"]
            and all(inspected[key] is False for key in (
                "testStarted", "projectCodeExecuted", "publicationAuthorized", "livePublication")),
            "unexpected inspection result")
    return inspected


def approvals(review):
    intent = review["intent"]
    authority = intent["authority"]
    binding = intent["binding"]
    actor = binding["actor"]
    parents = authority["parents"][actor]
    votes = count(review["independentVotes"])
    require(authority["mode"] == intent["profile"] == "review"
            and intent["actor"] == actor and intent["owner"] == binding["owner"] == authority["owners"][actor]
            and authority["grantRevision"] == binding["grantRevision"]
            and votes >= count(intent["reviewQuorum"]) > 0 and authority["independent"] is True
            and intent["requester"] in {p["id"] for p in parents if p["role"] == "restrictive"},
            "inconsistent grant or approvals")
    reviewers = None
    if "reviewers" in review:
        ids = review["reviewers"]
        require(isinstance(ids, list) and len(ids) == len(set(ids)) == votes
                and intent["requester"] not in ids, "inconsistent reviewers")
        reviewers = sorted(map(principal, ids))
    return {"stage": "D1", "event": "approved", "intentSha256": pin(review["digest"]),
            "actorRef": principal(actor), "ownerRef": principal(binding["owner"]),
            "grantRevision": count(binding["grantRevision"]), "policyRevision": count(binding["policyRevision"]),
            "parentRefs": [{"id": principal(p["id"]), "restrictive": p["role"] == "restrictive"} for p in parents],
            "reviewerRefs": reviewers, "independentVotes": votes, "budgetRef": principal(binding["budget"]),
            "maximumMicros": count(intent["maximumMicros"]), "model": "code-review",
            "catalogDigest": intent["catalogDigest"], "snapshotDigest": intent["snapshotDigest"]}


def measurements(site):
    metrics = ("cpuMillis", "peakMemoryBytes", "outboundBytes")
    if "workerResources" not in site:
        require("workerObservation" not in site, "incomplete observation")
        return {"resourceScope": None, **dict.fromkeys(metrics)}
    data = site["workerResources"]
    raw = site["workerObservation"]
    require(raw["cgroup"] == "/litek8s/pod" + site["podUid"].replace("-", "_") and raw["empty"] is True
            and count(raw["pollMillis"]) > 0 and (count(raw["cpuUsec"]) + 999) // 1000 == data["cpuMillis"]
            and count(raw["peakBytes"]) == data["peakMemoryBytes"] and count(raw["tx"]) == data["outboundBytes"],
            "inconsistent worker observation")
    require(data["scope"] == "worker-pod-cgroup-v2-eth0-tx-sampled"
            and all(count(data[key]) > 0 for key in metrics), "unverified resource scope")
    return {"resourceScope": data["scope"], "pollMillis": raw["pollMillis"], **{k: data[k] for k in metrics}}


def observed(site, review, inspected):
    export = inspected["reviewExport"]
    intent = review["intent"]
    assignment = intent["run"]
    usage = review["usage"]
    require(site["exportSha256"] == export["sha256"] and site["run"] == export["run"] == assignment["run"]
            and site["profile"] == intent["harness"] and site["profile"] in ("rig@1", "pi@1", "goose-managed@1")
            and site["images"]["worker"] == assignment["placement"]["image"]
            and site["test"] == export["testRequest"] and site["test"]["status"] == "pending"
            and site["usage"] == usage and 0 < len(usage) <= count(intent["maximumTurns"]) <= 8
            and site["observed"][-1] == ["cleaned", "succeeded", len(usage)]
            and any(row[0] == "ready" for row in site["observed"]), "different Job, export or model ledger")
    repository = intent.get("repository")
    if repository is not None:
        files = dict(review["artifacts"]["snapshot"]["files"])
        if len(files) == 3:
            files.pop("docs/reference.txt")
        project = {"editable": review["artifacts"]["snapshot"]["editable"], "files": files}
        require(export.get("repository") == repository == site["repository"]
                and repository["base"] == inspected["candidate"]["base"]
                and repository["snapshotDigest"] == "sha256:" + sha(canonical(project))
                and site["previewDigest"] == review["digest"]
                and site["omitted"] == intent["omitted"]
                and site["independentVotes"] == review["independentVotes"],
                "different review or repository base")
    else:
        require("repository" not in site and "repository" not in export, "unexpected repository")
    proofs = site["signed"]
    require(proofs and all(p["signature"] == "ES256 verified" and pin(p["sha256"])
                           and p.get("poduid", site["podUid"]) == site["podUid"] for p in proofs)
            and any(p["check"] == "running" and p["workerGuard"] is True and p["dnsRestricted"] is True
                    for p in proofs)
            and any(p["check"] == "management" and p["cleanupAuthorized"] is True
                    and p["checkedDenials"] is True and p["jobOutcome"] == "succeeded"
                    and p["poduid"] == site["podUid"] for p in proofs)
            and any(p["check"] == "destroyed" and p["stopped"] is True and p["workspaceRemoved"] is True
                    and p["poduid"] == site["podUid"] for p in proofs), "missing Job or cleanup evidence")
    require(re.fullmatch("[a-z0-9-]{1,50}", export["attempt"])
            and re.fullmatch("[a-z0-9-]{1,128}", export["run"]), "invalid assignment")
    events = [approvals(review), {
        "stage": "D1-D2", "event": "connectedJob", "adapter": site["profile"],
        "run": export["run"], "attempt": export["attempt"], "generation": count(export["generation"]),
        "jobRef": principal(site["jobUid"]), "podRef": principal(site["podUid"]),
        **measurements(site), "toolChargesMicros": None,
    }]
    require(site.get("skills") == intent.get("skills"), "different approved skills")
    if "skills" in intent:
        events[0]["skillDigests"] = sorted(intent["skills"].values())
    events[0]["approvedBase"] = repository["base"] if repository else None
    events[0]["repositoryRef"] = principal(repository["id"]) if repository else None
    requests = set()
    for turn, entry in enumerate(usage, 1):
        provider = principal(entry["providerRequest"])
        require(provider not in requests and count(entry["inputTokens"]) + count(entry["outputTokens"])
                == count(entry["totalTokens"]) and count(entry["chargedMicros"]) == intent["maximumMicros"] == 0,
                "invalid model accounting")
        requests.add(provider)
        events.append({"stage": "D1-D2", "event": "modelTurn", "turn": turn, "providerRef": provider,
                       "requestDigest": pin(entry["requestDigest"]), "responseDigest": pin(entry["responseDigest"]),
                       **{k: entry[k] for k in ("inputTokens", "outputTokens", "totalTokens", "chargedMicros")}})
    candidate = inspected["candidate"]
    events.extend([
        {"stage": "D2", "event": "proposedPatch", "patchDigest": export["patchDigest"],
         "inspectedBase": candidate["base"], "inspectedHead": candidate["head"],
         "originalSha256": pin(candidate["original_sha256"]), "proposedSha256": pin(candidate["proposed_sha256"])},
        {"stage": "D2", "event": "testRequested", "recipe": "rust-test@3", "status": "pending",
         "reference": site["test"]["reference"]},
        {"stage": "D2", "event": "jobCleaned", "observationDigests": [
            p["sha256"] for p in proofs if p["check"] == "destroyed"]},
    ])
    return events


def paired(args, candidate):
    record = audit.read(args.paired)
    require(record["manifest"].get("reviewSha256") == args.review_sha256, "unrelated machine evidence")
    audit_repository.verify(record, args.approved, args.source_key, args.supervisor_key, args.openssl)
    result = record["repository"]
    challenge = result["challenge"]
    item = challenge["candidate"]
    require(all(item[k] == candidate[k] for k in (
        "base", "head", "patch", "offset", "original_sha256", "proposed_sha256")), "changed Git candidate")
    job = result["assignment"]
    report = result["evidence"]["report"]
    machine = report["payload"]
    events = [{"stage": "D3", "event": "verifiedSyntheticBuild", "manifestSha256": args.approved,
               "grantSha256": item["grant"], "base": item["base"], "head": item["head"],
               "candidate": challenge["candidateId"], "attempt": job["attempt"], "generation": job["generation"],
               "boot": job["boot"], "reportSha256": audit_repository.digest(report),
               "offlineCeilingMicros": count(result["review"]["ceiling_micros"]),
               **{k: machine[k] for k in ("startedAt", "destroyedAt", "destroyed", "cpuMillis",
                                           "peakMemoryBytes", "outboundBytes", "costMicros")}}]
    for action in result["publication"]["events"]:
        intent = action["intent"]
        events.append({"stage": "D4", "event": intent["target"]["action"], "simulated": True,
                       "reviewerRef": principal(intent["reviewer"]), "approval": action["approval"],
                       "operation": intent["operation"], "branchReceipt": intent["target"]["branchReceipt"],
                       "reconciledReceipt": audit_repository.digest(action["reconciled"]),
                       "pullRequest": action["reconciled"]["payload"]["pullRequest"],
                       "projectedMicros": intent["projectedMicros"], "chargedMicros": None,
                       "outboundBytes": None, "cpuMillis": None, "peakMemoryBytes": None})
    return events


def timeline(args):
    pins = (args.paired, args.approved, args.source_key, args.supervisor_key)
    require(all(pins) or not any(pins), "incomplete paired evidence")
    review = read_pinned(args.review, args.review_sha256, 65536)
    site = read_pinned(args.site, args.site_sha256, 131072)
    inspected = inspect(args)
    events = observed(site, review, inspected)
    if args.paired:
        events.extend(paired(args, inspected["candidate"]))
    return {"coverage": "D1-D4-synthetic" if args.paired else "D1-D2-only",
            "reviewSha256": args.review_sha256, "siteSha256": args.site_sha256,
            "siteEvidence": "pinned-observer-summary", "nullMetrics": "unmeasured",
            "siteQualified": False, "publicationAuthorized": False, "timeline": events}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("review", "site", "actors", "git"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("review-sha256", "site-sha256", "git-sha256"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--paired", type=Path)
    for name in ("approved", "source-key", "supervisor-key"):
        parser.add_argument("--" + name)
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    try:
        print(json.dumps(timeline(parser.parse_args()), indent=2))
    except (ValueError, KeyError, TypeError, IndexError, AttributeError, OSError, subprocess.SubprocessError, RecursionError):
        parser.exit(1, "Invalid or mismatched evidence. No timeline generated.\n")
