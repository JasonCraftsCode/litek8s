#!/usr/bin/env python3
"""Report three matched trial pairs from bench/spec13-footprint.sh."""

import argparse
import json
import math
from pathlib import Path
import re
import statistics


METRICS = (
    ("Orchestrator idle PSS (MiB)", "idle_pss_kib", 1024),
    ("Orchestrator peak PSS (MiB)", "peak_pss_kib", 1024),
    ("Service idle cgroup memory (MiB)", "idle_server_cgroup_bytes", 1024**2),
    ("Service peak cgroup memory (MiB)", "peak_server_cgroup_bytes", 1024**2),
    ("Runtime peak cgroup memory (MiB)", "peak_runtime_cgroup_bytes", 1024**2),
    ("Lowest sampled MemAvailable (MiB)", "min_mem_available_kib", 1024),
    ("Service idle CPU (% of one core)", "idle_server_cpu_pct_one_core", 1),
    ("Guest idle CPU (% of one core)", "idle_guest_cpu_pct_one_core", 1),
    ("Initial API readiness (ms)", "api_ready_ms", 1),
    ("Initial Node readiness (ms)", "node_ready_ms", 1),
    ("Restart API readiness (ms)", "restart_api_ready_ms", 1),
    ("Restart Node readiness (ms)", "restart_node_ready_ms", 1),
    ("Cold deploy (ms)", "cold_deploy_ms", 1),
    ("Warm deploy (ms)", "warm_deploy_ms", 1),
    ("Pod replacement (ms)", "replacement_ms", 1),
    ("Local Pod LIST p99 (ms)", "api_list_p99_ms", 1),
    ("Service HTTP via DNS p99 (ms, including exec)", "service_dns_http_p99_ms", 1),
    ("Executable size (MiB)", "binary_bytes", 1024**2),
)
GATES = {"mem_available_above_floor", "no_oom_kills", "no_swap", "idle_pss_at_most_65_mib"}


def read_trial(directory, lane):
    def value(name):
        return (directory / name).read_text().strip()

    row = json.loads(value("result.json"))
    gates = row["gates"]
    if row["schema"] != 1 or row["passed"] is not True or set(gates) != GATES or not all(v is True for v in gates.values()):
        raise ValueError(f"failed or unsupported trial: {directory}")
    if value("lane.txt") != lane:
        raise ValueError(f"unexpected lane: {directory}")
    rev, digest = value("revision.txt"), value("binary-sha256.txt")
    size, guest_sha, _version = value("binary.txt").splitlines()
    if (not re.fullmatch(r"[0-9a-f]{40}", rev) or not re.fullmatch(r"[0-9a-f]{64}", digest)
            or guest_sha.split()[0] != digest or int(size) <= 0):
        raise ValueError(f"missing or inconsistent binary provenance: {directory}")
    row["binary_bytes"] = int(size)
    for _, key, _ in METRICS:
        number = row[key]
        if type(number) not in (float, int) or not math.isfinite(number) or number < 0:
            raise ValueError(f"invalid {key}: {directory}")
    profile = row["profile"]
    if (profile["ram_mib"] != 512 or profile["vcpus"] not in (1, 2) or profile["cycles"] < 2
            or row["oom_kills_since_boot"] != 0 or not 0 < profile["floor_mib"] < row["min_mem_available_kib"] / 1024
            or not 0 < row["idle_pss_kib"] <= 65 * 1024 or len(row["lifecycles"]) != profile["cycles"]
            or row["service_dns_http_probes"] != 15 * profile["cycles"]):
        raise ValueError(f"trial did not exercise the configured gates: {directory}")
    return row, (rev, digest), (profile, value("guest-profile.txt"), value("vm-profile.txt"))


def spread(values):
    return f"{statistics.median(values):.3f} [{min(values):.3f}, {max(values):.3f}]"


def report(directory):
    lanes, artifacts, profile = {"base": [], "head": []}, {}, None
    for pair in range(1, 4):
        for lane in lanes:
            row, binary, settings = read_trial(directory / f"{pair}-{lane}", lane)
            if profile is not None and settings != profile:
                raise ValueError(f"guest OS, kernel, storage, runtime, client or test settings vary in pair {pair} ({lane})")
            if lane in artifacts and binary != artifacts[lane]:
                raise ValueError(f"binary changed within the {lane} lane")
            profile = settings
            artifacts[lane] = binary
            lanes[lane].append(row)

    mode = "base against base" if artifacts["base"] == artifacts["head"] else "base against head"
    settings = profile[0]
    lines = [f"## 512 MiB / {settings['vcpus']} vCPU, {mode}", "",
             f"All six trials passed. MemAvailable floor {settings['floor_mib']} MiB. Zero guest OOM kills.", ""]
    for lane, (revision, sha) in artifacts.items():
        lines.append(f"- {lane.capitalize()} `{revision}` with SHA-256 `{sha}`")
    lines.extend(["", "| Metric | Base median [min, max] | Head median [min, max] | Matched head − base median [min, max] |",
                  "| --- | ---: | ---: | ---: |"])
    for label, key, scale in METRICS:
        before = [row[key] / scale for row in lanes["base"]]
        after = [row[key] / scale for row in lanes["head"]]
        deltas = [b - a for a, b in zip(before, after)]
        lines.append(f"| {label} | {spread(before)} | {spread(after)} | {spread(deltas)} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    try:
        print(report(args.results))
    except (KeyError, ValueError, OSError, TypeError, IndexError) as error:
        parser.exit(1, f"spec13 report: {error}\n")


if __name__ == "__main__":
    main()
