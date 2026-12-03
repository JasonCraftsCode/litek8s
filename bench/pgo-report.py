#!/usr/bin/env python3
"""Summarize a completed pgo-run.sh comparison."""

import argparse
import json
import pathlib
import statistics

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("build_dir", type=pathlib.Path)
parser.add_argument("tag", help="tag passed to the comparison runner")
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--paired", action="store_true", help="report pgo-run.sh pair or pair-all")
mode.add_argument("--shim", action="store_true", help="report pgo-run.sh compare-shim")
parser.add_argument("--unstripped-bytes", type=int, nargs=2, metavar=("BEFORE", "AFTER"),
                    help="sizes of matching builds with symbols retained, in bytes")
args = parser.parse_args()
results_dir = args.build_dir / "results"

baseline, candidate = ("base", "head") if args.paired else ("stock", "optimize")
before_label, after_label = ("Base", "Head") if args.paired else ("Stock", "PGO")
if args.shim:
    baseline, candidate = "optimize-core", "optimize"
    first_result = results_dir / f"{args.tag}-shim-1.json"
    if first_result.is_file() and first_result.stat().st_size and json.loads(first_result.read_text())["stage"] == "optimize":
        baseline, candidate = "optimize", "optimize-shim"
    before_label, after_label = "Core PGO", "Core and shim PGO"

def measurements(rows, *keys):
    values = []
    for row in rows:
        value = row
        for key in keys:
            value = value[key]
        values.append(value)
    return values

def median(rows, *keys):
    return statistics.median(measurements(rows, *keys))

def metric(label, unit, scale, *keys):
    before, after = (median(rows, *keys) * scale for rows in (stock, pgo))
    bands = ""
    if args.paired or args.shim:
        for rows in stock, pgo:
            values = measurements(rows, *keys)
            bands += f" {min(values)*scale:.3f}–{max(values)*scale:.3f} |"
    print(f"| {label} ({unit}) | {before:.3f} | {after:.3f} | {after-before:+.3f} |{bands}")

all_roles = ("shim", "worker", "follower", "single", "leader")
available = {role for role in all_roles if any(results_dir.glob(f"{args.tag}-{role}-*.json"))}
if args.shim:
    roles = ("shim",)
elif available & {"shim", "follower"}:
    roles = all_roles
elif args.paired:
    roles = ("single",)
else:
    roles = ("worker", "single", "leader") if "worker" in available else ("single", "leader")
pgo_memory = {}
for topology in roles:
    rows = []
    for index in range(1, 7):
        path = results_dir / f"{args.tag}-{topology}-{index}.json"
        if not path.is_file() or not path.stat().st_size:
            parser.error(f"missing completed case: {path}")
        rows.append(json.loads(path.read_text()))
    stock = [row for row in rows if row["stage"] == baseline]
    pgo = [row for row in rows if row["stage"] == candidate]
    if len(stock) != 3 or len(pgo) != 3 or any(row["topology"] != topology for row in rows):
        parser.error(f"expected three {baseline} and three {candidate} results for {topology}")
    print(f"\n### {topology}\n")
    header = f"| Median of three runs | {before_label} | {after_label} | Change |"
    separator = "|---|---:|---:|---:|"
    if args.paired or args.shim:
        header += f" {before_label} min–max | {after_label} min–max |"
        separator += "---:|---:|"
    print(header)
    print(separator)
    if topology == "shim":
        for scenario, count in (("one", 1), ("eight", 8)):
            if any(row["shims"][scenario]["count"] != count for row in rows):
                parser.error(f"expected {count} shims in each {scenario} sample")
            for field, label in (("Pss", "PSS"), ("Pss_File", "file-backed PSS"), ("Pss_Anon", "anonymous PSS")):
                metric(f"{count} shim{'s' if count > 1 else ''} total {label}", "KiB", 1, "shims", scenario, field)
            if count > 1:
                metric("Mean PSS per shim at eight shims", "KiB", 1 / count, "shims", scenario, "Pss")
        continue
    for phase in ("idle", "peak", "settled"):
        metric(f"{phase.capitalize()} PSS", "MiB", 1/1024, f"{phase}_pss_kib", "Pss")
    pgo_memory[topology] = [median(pgo, f"{phase}_pss_kib", "Pss") for phase in ("idle", "peak")]
    metric("Idle file PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_File")
    metric("Idle anonymous PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_Anon")
    metric("Peak sample file PSS", "MiB", 1/1024, "peak_pss_kib", "Pss_File")
    metric("Peak sample anonymous PSS", "MiB", 1/1024, "peak_pss_kib", "Pss_Anon")
    if all("api_ready_ms" in row for row in rows):
        metric("Startup to API ready", "ms", 1, "api_ready_ms")
        metric("Startup to Node Ready", "ms", 1, "node_ready_ms")
    if all("idle_cpu_core_pct" in row for row in rows):
        metric("Idle CPU over 15 s", "% of one core", 1, "idle_cpu_core_pct")
        metric("Idle cgroup memory", "MiB", 1/1024**2, "idle_cgroup_bytes")
        metric("Peak cgroup memory", "MiB", 1/1024**2, "peak_cgroup_bytes")
    if all("scale_ms" in row for row in rows):
        metric("Scale and verify traffic", "s", 0.001, "scale_ms")
    if topology != "worker":
        metric("Pod LIST p50", "ms", 1, "list_pods", "p50_ms")
        metric("Pod LIST p99", "ms", 1, "list_pods", "p99_ms")
    for label, key in (("Deploy", "deploy_ms"), ("Rollout", "rollout_ms"),
                       ("Pod recovery", "pod_recovery_ms")):
        metric(label, "s", 0.001, key)
    if topology == "leader":
        metric("Leader failover", "s", 0.001, "leader_failover_ms")
    for name, samples in ((before_label, stock), (after_label, pgo)):
        errors = sum(row["service_errors"] for row in samples)
        requests = sum(row["service_requests"] for row in samples)
        print(f"\n{name} Service probe errors: {errors}/{requests}.")
        if topology == "leader":
            errors = sum(row["failover_service_errors"] for row in samples)
            requests = sum(row["failover_service_requests"] for row in samples)
            print(f"{name} Service probe errors during failover and rejoin: {errors}/{requests}.")

ordering = ("worker", "single", "leader")
if all(role in pgo_memory for role in ordering) and not args.paired:
    for index, phase in enumerate(("idle", "peak")):
        measurements = [pgo_memory[role][index] for role in ordering]
        observed = measurements[0] < measurements[1] < measurements[2]
        sizes = ", ".join(f"{role} {value/1024:.3f} MiB" for role, value in zip(ordering, measurements))
        print(f"\nPGO {phase} PSS order: {'observed' if observed else 'failed'} ({sizes}).")

before, after = (args.build_dir.joinpath(name).stat().st_size for name in (baseline, candidate))
if args.unstripped_bytes:
    before_unstripped, after_unstripped = args.unstripped_bytes
    if before_unstripped < before or after_unstripped < after:
        parser.error("unstripped sizes must be at least the sizes of the measured executables")
    print(f"\n| Executable size (bytes) | {before_label} | {after_label} | Change |")
    print("|---|---:|---:|---:|")
    print(f"| Stripped | {before} | {after} | {after-before:+d} |")
    print(f"| Unstripped | {before_unstripped} | {after_unstripped} | {after_unstripped-before_unstripped:+d} |")
elif args.paired:
    print("\n| Executable size (bytes) | Base | Head | Change |")
    print("|---|---:|---:|---:|")
    print(f"| File size | {before} | {after} | {after-before:+d} |")
else:
    print(f"\n| Executable size | {before_label} | {after_label} | Change |")
    print("|---|---:|---:|---:|")
    before, after = before / 1024**2, after / 1024**2
    print(f"| File size (MiB) | {before:.3f} | {after:.3f} | {after-before:+.3f} |")
