"""Recompute medians, verify raw checksums, and check the final ten Public PGO trials."""

import hashlib
import json
from pathlib import Path
import re
import statistics
import sys

ROOT = Path(__file__).resolve().parent
KEY = "public-pgo"
LABEL = "Public PGO v0.2.26"
PUBLIC = "Public v0.2.26"

sys.path.insert(0, str(ROOT.parents[1]))

from resource_summary import read_summary


def verify():
    summary = read_summary(ROOT)
    builds = {b["key"]: b for b in summary["releases"]}
    for build in builds.values():
        if build["completed"] != {"single": 5, "six": 5} or not build["approved"]:
            raise ValueError(f"incomplete series {build['label']}")
    if builds[KEY]["revision"] != builds["public"]["revision"]:
        raise ValueError("baseline and candidate use different source revisions")
    if summary["completed_trials"] != 20 or summary["planned_trials"] != 20:
        raise ValueError("wrong trial count")
    candidate_sha = builds[KEY]["binary_sha256"]

    expected, samples, requests = {}, 0, 0
    for attempt in ROOT.glob(f"raw/trials/*/{KEY}/round-*/*/attempt.json"):
        metadata = json.loads(attempt.read_text())
        if metadata["status"] != "completed":
            continue
        trial = attempt.parent
        if metadata["teardown"] != "completed" or metadata["binary_sha256"] != candidate_sha:
            raise ValueError(f"bad identity or teardown in {trial}")
        counts = json.loads((trial / "exercise.json").read_text())["http_requests"]
        if set(counts.values()) != {120} or len(counts) != len(metadata["nodes"]):
            raise ValueError(f"incomplete workload in {trial}")
        requests += sum(counts.values())
        for node in metadata["nodes"]:
            journal = (trial / f"{node}-journal.log").read_text()
            if not re.search(r"^NRestarts=0$", journal, re.M) or re.search(r"Out of memory: Killed process|oom-kill:", journal):
                raise ValueError(f"service restart or OOM on {node} in {trial}")
            for phase, length, aggregate in (("idle", 16, statistics.median), ("peak", 25, max)):
                raw = trial / f"{node}-{phase}.jsonl"
                lines = [json.loads(line) for line in raw.read_text().splitlines()]
                if [r["tick"] for r in lines] != list(range(length)):
                    raise ValueError(f"invalid sample window {raw}")
                samples += length
                expected.setdefault((lines[0]["role"], phase), []).append(
                    aggregate([r["process"]["pss_kib"]/1024 for r in lines]))
    if (samples, requests) != (1435, 4200):
        raise ValueError(f"wrong totals: {samples} samples, {requests} requests")

    original = ROOT.parent / "2026-12-04-verified-release-resource"
    baseline = {(r["fixture"], r["scenario"], r["metric"], r["phase"]): r
                for r in read_summary(original)["summary"] if r["build"] == PUBLIC}
    hashes = {}
    for row in summary["summary"]:
        identity = (row["fixture"], row["scenario"], row["metric"], row["phase"])
        ref = baseline[identity]
        if row["build"] == PUBLIC:
            if any(row[field] != ref[field] for field in ("min", "median", "mean", "max", "n", "observations")):
                raise ValueError(f"shipped baseline changed in {identity}")
        else:
            if row["build"] != LABEL:
                raise ValueError(f"unexpected series {row['build']}")
            if row["median"] is not None and ref["median"] is not None:
                if row["delta_baseline"] != row["median"] - ref["median"]:
                    raise ValueError(f"baseline delta differs in {identity}")
            values = expected.get((row["scenario"], row["phase"]))
            if row["metric"] == "memory" and values is not None:
                if (min(values), statistics.median(values), max(values)) != (row["min"], row["median"], row["max"]):
                    raise ValueError(f"server PSS differs from raw {identity}")
            for obs in row["observations"]:
                path = ROOT / obs["raw"]
                if path not in hashes:
                    hashes[path] = hashlib.sha256(path.read_bytes()).hexdigest()
                if obs["raw_sha256"] != hashes[path] or obs["binary_sha256"] != candidate_sha:
                    raise ValueError(f"PGO sample identity mismatch in {path}")

    print(f"Verified 10 fresh PGO trials, {samples} samples and {requests} requests, "
          f"{len(hashes)} raw observation files, and 10 retained shipped Public trials.")


if __name__ == "__main__":
    verify()
