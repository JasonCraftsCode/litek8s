#!/usr/bin/env python3
"""Summarize the per-pair JSON from perf-compare.sh --pairs."""

import argparse
import json
import math
import sys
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


def read_result(path):
    with path.open() as source:
        try:
            result = json.load(source)
        except ValueError as error:
            raise ValueError(f"{path}: {error}") from error
    if not isinstance(result, dict):
        raise ValueError(f"{path}: expected API scenarios")
    for scenario in SCENARIOS:
        if scenario not in result:
            raise ValueError(f"{path}: missing scenario {scenario}")
    # Match the Rust comparator's Outcome fields, including scenarios it
    # deserializes even when the report has no rows for them.
    for scenario, outcome in result.items():
        if not isinstance(outcome, dict):
            raise ValueError(f"{path}: invalid scenario {scenario}")
        fields = {"ops_per_sec", "p50_ms", "p90_ms", "p99_ms", "max_ms"}
        if scenario in SCENARIOS:
            fields.update(key for key, _ in metrics(scenario))
        fields.update(key for key in ("p999_ms", "total_ms") if outcome.get(key) is not None)
        for key in sorted(fields):
            value = outcome.get(key)
            if (type(value) not in (float, int) or value < 0
                    or value > sys.float_info.max or not math.isfinite(value)):
                raise ValueError(f"{path}: missing or invalid {scenario}.{key}")
        count = outcome.get("count")
        if type(count) is not int or not 0 < count < 2**64:
            raise ValueError(f"{path}: missing or invalid {scenario}.count")
        errors = outcome.get("errors")
        if type(errors) is not int or errors != 0:
            raise ValueError(f"{path}: {scenario}.errors must be zero (got {errors!r})")
        if "p999_ms" in outcome and outcome["p999_ms"] is None:
            raise ValueError(f"{path}: invalid {scenario}.p999_ms")
    return result


def spread(values, fmt=".3f"):
    return f"{median(values):{fmt}} [{min(values):{fmt}}, {max(values):{fmt}}]"


def report(work, count):
    pairs = [
        (read_result(work / f"base-{index}.json"), read_result(work / f"head-{index}.json"))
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
    parser.add_argument("work", type=Path, nargs="?", help="directory containing base-N.json and head-N.json")
    parser.add_argument("pairs", type=int, nargs="?", help="number of completed pairs")
    parser.add_argument("--validate", type=Path, metavar="FILE", help="verify one raw measurement before comparing")
    args = parser.parse_args()
    try:
        if args.validate:
            if args.work is not None or args.pairs is not None:
                parser.error("--validate takes a measurement file only")
            read_result(args.validate)
        else:
            if args.work is None or args.pairs is None or args.pairs < 3:
                parser.error("expected a work directory and at least three pairs")
            report(args.work, args.pairs)
    except (OSError, ValueError) as error:
        parser.error(str(error))
