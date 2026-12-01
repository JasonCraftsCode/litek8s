#!/usr/bin/env python3
"""Summarize the per-pair JSON from perf-compare.sh --pairs."""

import argparse
import json
import math
from pathlib import Path
from statistics import median

SCENARIOS = (
    "create", "get", "list_all", "list_selector", "list_table", "patch",
    "rollout_under_load", "schedule", "watch_latency",
)


def metrics(scenario):
    if scenario == "watch_latency":
        return (
            ("p50_ms", "Write-to-watch p50 (ms)"),
            ("p90_ms", "Write-to-watch p90 (ms)"),
            ("p99_ms", "Write-to-watch p99 (ms)"),
            ("p999_ms", "Write-to-watch p99.9 (ms)"),
        )
    if scenario == "schedule":
        return (("ops_per_sec", "Pod binding rate (pods/s)"), ("total_ms", "All Pods bound (ms)"))
    if scenario == "rollout_under_load":
        return (("p50_ms", "ReplicaSet wait p50 (ms)"),)
    return (("ops_per_sec", "Throughput (ops/s)"), ("p99_ms", "Request p99 (ms)"))


def read_result(work, side, index):
    path = work / f"{side}-{index}.json"
    with path.open() as source:
        try:
            result = json.load(source)
        except ValueError as error:
            raise ValueError(f"{path}: {error}") from error
    if not isinstance(result, dict):
        raise ValueError(f"{path}: expected API scenarios")
    for scenario in SCENARIOS:
        outcome = result.get(scenario)
        if not isinstance(outcome, dict):
            raise ValueError(f"{path}: missing scenario {scenario}")
        for key, _ in metrics(scenario):
            value = outcome.get(key)
            if type(value) not in (float, int) or not math.isfinite(value) or value < 0:
                raise ValueError(f"{path}: missing or invalid {scenario}.{key}")
    return result


def spread(values, fmt=".3f"):
    return f"{median(values):{fmt}} [{min(values):{fmt}}, {max(values):{fmt}}]"


def report(work, count):
    pairs = [
        (read_result(work, "base", index), read_result(work, "head", index))
        for index in range(1, count + 1)
    ]
    rows = []
    for scenario in SCENARIOS:
        for key, label in metrics(scenario):
            base = [before[scenario][key] for before, _ in pairs]
            head = [after[scenario][key] for _, after in pairs]
            deltas = [after - before for before, after in zip(base, head)]
            rows.append(
                f"| `{scenario}` | {label} | {spread(base)} | {spread(head)} | "
                f"{median(head) - median(base):+.3f} | {spread(deltas, '+.3f')} |"
            )
    print(f"### API speed across {count} base/head pairs\n")
    print("Ranges show the minimum and maximum observed across pairs. Deltas use head minus base.")
    print("Each metric shown was measured on both revisions in every pair.\n")
    print("| Scenario | Metric | Base median [min, max] | Head median [min, max] | "
          "Difference of medians | Paired delta median [min, max] |")
    print("|---|---|---:|---:|---:|---:|")
    print("\n".join(rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path, help="directory containing base-N.json and head-N.json")
    parser.add_argument("pairs", type=int, help="number of completed pairs")
    args = parser.parse_args()
    if args.pairs < 3:
        parser.error("expected at least three pairs")
    try:
        report(args.work, args.pairs)
    except (OSError, ValueError) as error:
        parser.error(str(error))
