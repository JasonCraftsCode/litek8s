"""Recheck the Fedora tables against all 87 trials and 153 staged binary pairs."""
from collections import Counter, defaultdict
import csv
import gzip
import json
import math
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parent
NODES = {"leader": 3, "follower": 3, "worker": 2, "single": 1, "shim": 1, "microvm": 1, "microvm-shared": 1}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read(name):
    data = (ROOT / name).read_bytes()
    return json.loads(gzip.decompress(data) if name.endswith(".gz") else data)


def builds(phase):
    records = read(f"{phase}/builds.json")
    receipt = read(f"{phase}/receipt.json")
    for variant in ("release", "replay"):
        for key in ("source_revision", "source_input_digest", "binary_sha256", "shim_sha256", "profile_sha256"):
            check(records[variant][key] == receipt[key], (phase, variant, key))
    return records


def verify_nodes(staged, tag, role, record):
    pair = {"litek8s": record["binary_sha256"], "litek8s-shim": record["shim_sha256"]}
    check(staged.pop(tag) == {f"pgo{i + 1}": pair for i in range(NODES[role])}, tag)


def compare(staged):
    records = builds("initial")
    trials = read("initial/trials.json.gz")
    check(set(trials) == set(NODES), "unexpected or missing topology")
    groups = defaultdict(list)
    for role, rows in trials.items():
        check(Counter(row["arm"] for row in rows.values()) == dict.fromkeys(
            ("base", "release", "size", "sizes"), 3), role)
        for tag, row in rows.items():
            arm = row["arm"]
            verify_nodes(staged, tag, role, records[arm])
            for key, value in row["metrics"].items():
                groups[role, arm, key].append(value)
    with (ROOT / "initial/summary.csv").open(newline="") as stream:
        for row in csv.DictReader(stream):
            key = row["role"], row["arm"], row["metric"]
            values = groups.pop(key)
            for name, op in (("n", len), ("min", min), ("median", median), ("max", max), ("sum", sum)):
                check(math.isclose(op(values), float(row[name])), (key, name))
    check(not groups, "metrics missing from summary")
    return records["release"]


def recovery(staged, training):
    release = builds("final")["release"]
    overview = read("final/overview.json")
    check(overview["profile_revision"] == training["source_revision"], "training revision")
    check(release["profile_sha256"] == training["profile_sha256"], "training profile")
    check(overview["build"] == read("final/receipt.json"), "recovery receipt")
    rows = []
    for trial in read("final/trials.json.gz"):
        tag = trial["tag"]
        verify_nodes(staged, tag, "leader", release)
        check(trial["topology"] == "leader" and trial["fixed_cpu"]["count"] == 200, tag)
        rows.append(dict(tag=tag, leader_failover_ms=trial["leader_failover_ms"],
                         failover_requests=trial["failover_service_requests"],
                         failover_errors=trial["failover_service_errors"],
                         ordinary_requests=trial["service_requests"], ordinary_errors=trial["service_errors"],
                         idle_pss_mib=trial["idle_pss_kib"]["Pss"] / 1024,
                         peak_pss_mib=trial["peak_pss_kib"]["Pss"] / 1024, idle_cpu_pct=trial["idle_cpu_core_pct"],
                         fixed_200_cpu_ms=trial["fixed_cpu"]["cpu_usec"] / 1000, list_p99_ms=trial["list_pods"]["p99_ms"],
                         rollout_ms=trial["rollout_ms"], pod_recovery_ms=trial["pod_recovery_ms"]))
    check(len(rows) == 3 and rows == overview["trials"], "recovery measurements")
    check({k: median(r[k] for r in rows) for k in rows[0] if k != "tag"} == overview["medians"], "medians")
    totals = {k: sum(r[k] for r in rows) for k in ("ordinary_requests", "ordinary_errors",
                                                   "failover_requests", "failover_errors")}
    check(totals == overview["probes"], "request totals")


if __name__ == "__main__":
    staged = read("staged.json.gz")
    training = compare(staged)
    recovery(staged, training)
    check(not staged, "unexpected trial")
    print("Verified the compiler comparison and recovery measurements.")
