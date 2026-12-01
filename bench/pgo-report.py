#!/usr/bin/env python3
"""Summarize a completed pgo-run.sh comparison."""

import argparse
import json
import pathlib
import statistics

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("build_dir", type=pathlib.Path)
parser.add_argument("tag", help="tag passed to pgo-run.sh compare")
args = parser.parse_args()

def median(rows, *keys):
    values = []
    for row in rows:
        value = row
        for key in keys:
            value = value[key]
        values.append(value)
    return statistics.median(values)

def metric(label, unit, scale, *keys):
    before, after = (median(rows, *keys) * scale for rows in (stock, pgo))
    print(f"| {label} ({unit}) | {before:.3f} | {after:.3f} | {after-before:+.3f} |")

results_dir = args.build_dir / "results"
# Older comparisons covered just the two control plane roles.
has_worker = any(results_dir.glob(f"{args.tag}-worker-*.json"))
roles = ("worker", "single", "leader") if has_worker else ("single", "leader")
pgo_memory = {}
for topology in roles:
    rows = []
    for index in range(1, 7):
        path = results_dir / f"{args.tag}-{topology}-{index}.json"
        if not path.is_file() or not path.stat().st_size:
            parser.error(f"missing completed case: {path}")
        rows.append(json.loads(path.read_text()))
    stock = [row for row in rows if row["stage"] == "stock"]
    pgo = [row for row in rows if row["stage"] == "optimize"]
    if len(stock) != 3 or len(pgo) != 3 or any(row["topology"] != topology for row in rows):
        parser.error(f"expected three stock and three PGO results for {topology}")
    print(f"\n### {topology}\n")
    print("| Median of three runs | Stock | PGO | Change |")
    print("|---|---:|---:|---:|")
    for phase in ("idle", "peak", "settled"):
        metric(f"{phase.capitalize()} PSS", "MiB", 1/1024, f"{phase}_pss_kib", "Pss")
    pgo_memory[topology] = [median(pgo, f"{phase}_pss_kib", "Pss") for phase in ("idle", "peak")]
    metric("Idle file PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_File")
    metric("Idle anonymous PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_Anon")
    if topology != "worker":
        metric("Pod LIST p50", "ms", 1, "list_pods", "p50_ms")
        metric("Pod LIST p99", "ms", 1, "list_pods", "p99_ms")
    for label, key in (("Deploy", "deploy_ms"), ("Rollout", "rollout_ms"),
                       ("Pod recovery", "pod_recovery_ms")):
        metric(label, "s", 0.001, key)
    if topology == "leader":
        metric("Leader failover", "s", 0.001, "leader_failover_ms")
    for name, samples in (("Stock", stock), ("PGO", pgo)):
        errors = sum(row["service_errors"] for row in samples)
        requests = sum(row["service_requests"] for row in samples)
        print(f"\n{name} Service probe errors: {errors}/{requests}.")
        if topology == "leader":
            errors = sum(row["failover_service_errors"] for row in samples)
            requests = sum(row["failover_service_requests"] for row in samples)
            print(f"{name} Service probe errors during failover and rejoin: {errors}/{requests}.")

if has_worker:
    for index, phase in enumerate(("idle", "peak")):
        measurements = [pgo_memory[role][index] for role in roles]
        observed = measurements[0] < measurements[1] < measurements[2]
        sizes = ", ".join(f"{role} {value/1024:.3f} MiB" for role, value in zip(roles, measurements))
        print(f"\nPGO {phase} PSS order: {'observed' if observed else 'failed'} ({sizes}).")

print("\n| Executable size | Stock | PGO | Change |")
print("|---|---:|---:|---:|")
before, after = (args.build_dir.joinpath(name).stat().st_size / (1024**2)
                 for name in ("stock", "optimize"))
print(f"| File size (MiB) | {before:.3f} | {after:.3f} | {after-before:+.3f} |")
