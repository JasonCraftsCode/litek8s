#!/usr/bin/env python3
"""Compare the runtime profiles from the matrix in bench/PGO.md."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
import sys

TOPOLOGIES = {"crun": "microvm-crun", "dedicated": "microvm", "shared": "microvm-shared"}


def working_set(sample):
    # The runtime cgroup includes the VMM. Its resident guest pages are
    # already counted here, so adding guest PSS would double count them.
    return sum(sample[key]["working_set_bytes"] for key in ("host_agent_cgroup", "host_runtime_cgroup"))


def compare(build, replicas, cache, budget, inputs):
    def match(key, value):
        if inputs.setdefault(key, value) != value:
            raise ValueError(f"mismatched {key} across runtime profiles or matrix cells")

    results = {}
    for runtime, topology in TOPOLOGIES.items():
        tag = f"{runtime}-{cache}-{replicas}"
        # First require the normal report's exact binary, guest identity,
        # replacement cohort, profile pairing and helper teardown checks.
        subprocess.run([sys.executable, str(Path(__file__).with_name("pgo-report.py")),
                        "--microvm", runtime, str(build), tag], check=True, stdout=subprocess.DEVNULL)
        rows = []
        for index in range(1, 7):
            path = build / "results" / f"{tag}-{topology}-{index}.json"
            row = json.loads(path.read_text())
            p = row["provenance"]
            digest = row.get("cold_pull_manifest")
            if ((row["cache"], row["replicas"]) != (cache, replicas)
                    or (cache == "warm" and (row["image_pull_events"] != 0 or digest))
                    or (cache == "cold" and (not digest or not p["image_ids"]
                        or any(not value.endswith("@" + digest) for value in p["image_ids"])))):
                raise ValueError(f"{path}: inconsistent cache or replica evidence")
            match("node and workload", (p["linux_release"], p["node_cpus"], p["node_mem_total_kib"],
                                        p["image"], tuple(p["image_ids"]), p["memory_limit"]))
            if runtime == "shared":
                match("shared RuntimeClass", p["shared_class_sha256"])
            if budget > p["node_mem_total_kib"] * 1024:
                raise ValueError(f"{path}: budget exceeds measured node memory")
            if runtime != "crun":
                manifest = p["guest_manifest"]
                checksums = manifest["sha256"]
                match("guest inputs", (p["helper_sha256"], manifest["guestProtocolVersion"], manifest["kernelRelease"],
                                       checksums["vmlinux"], checksums["initrd.gz"], checksums["PACKAGES.txt"]))
                match(f"{row['stage']} root image", checksums["root.img"])
            rollout = row.get("rollout")
            if not rollout or rollout["max_active_pods"] != replicas + 1:
                raise ValueError(f"{path}: expected a measured one-Pod surge")
            if rollout["service"]["errors"]:
                raise ValueError(f"{path}: Service errors during rollout")
            if row["stage"] == "optimize-microvm":
                rows.append((working_set(row["idle"]), max(map(working_set, row["loaded"])),
                             max(map(working_set, rollout["samples"]))))
        results[runtime] = (median(v[0] for v in rows), median(v[1] for v in rows), max(v[2] for v in rows))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    parser.add_argument("--replicas", type=int, default=3)
    parser.add_argument("--budget-mib", type=int, required=True,
                        help="maximum combined host agent and runtime working set during shared rollout")
    args = parser.parse_args()
    if args.replicas < 2 or args.budget_mib < 1:
        parser.error("set a multi-Pod replica count and a positive rollout budget")
    budget = args.budget_mib * 2**20
    print("| Cache | Pods | Runtime | Median idle MiB | Median loaded peak MiB | Worst rollout MiB |")
    print("|---|---:|---|---:|---:|---:|")
    errors = []
    inputs = {}
    for cache in ("warm", "cold"):
        for count in (1, args.replicas):
            results = compare(args.build, count, cache, budget, inputs)
            for runtime, samples in results.items():
                print(f"| {cache} | {count} | {runtime} | " + " | ".join(f"{v / 2**20:.2f}" for v in samples) + " |")
            if results["shared"][2] > budget:
                errors.append(f"{cache} {count} Pods exceeded the shared rollout budget")
            if count > 1 and any(results["shared"][i] >= results["dedicated"][i] for i in (0, 1)):
                errors.append(f"{cache} {count} Pods did not reduce both idle and loaded working set")
    if errors:
        parser.error(", ".join(errors))


if __name__ == "__main__":
    main()
