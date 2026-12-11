#!/usr/bin/python3
"""Record LLVM profile lookups and accepted block counts for the product crates."""

import gzip
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys


def argument(args, name):
    return args[args.index(name) + 1] if name in args else None


def record(args, kind):
    out = Path("/evidence")
    (out / f"rustc-{kind}.txt").write_text(shlex.join(args) + "\n")
    flags = ["-pgo-warn-missing-function", "-no-pgo-warn-mismatch=false",
             "-no-pgo-warn-mismatch-comdat-weak=false", "-pgo-view-counts=text"]
    product = re.compile(r"^_ZN7litek8s")
    discard = re.compile(r"(\S+) Hash = (\d+) up to (\d+) count discarded")
    count = re.compile(r"\bcount = (\d+)\s*$")
    groups = {"server": "4kube6server", "controller": "4kube11controllers",
              "shim_log": "4crun4logs6Filter6render", "binary_entry": "7litek8s4main"}
    result = {
        "missing": 0, "mismatched": 0, "nonzero_mismatches": 0, "discarded_upper_bound": 0,
        "product_missing": 0, "product_mismatched": 0, "accepted_nonzero": 0,
        "product_accepted_nonzero": 0, "probes": {group: [] for group in groups},
    }
    name = None
    maximum = 0
    block_counts = []

    def finish_function():
        if not name or not maximum:
            return
        result["accepted_nonzero"] += 1
        if not product.match(name):
            return
        result["product_accepted_nonzero"] += 1
        for group, path in groups.items():
            if path in name:
                probes = result["probes"][group]
                probes.append({"function": name, "maximum_block_count": maximum,
                               "sample_block_counts": block_counts})
                probes.sort(key=lambda probe: probe["maximum_block_count"], reverse=True)
                del probes[5:]

    with subprocess.Popen(args + [f"-Cllvm-args={flag}" for flag in flags], stderr=subprocess.PIPE,
                          text=True, errors="replace") as compiler, \
            gzip.open(out / f"lookups-{kind}.tsv.gz", "wt") as lookups:
        lookups.write("status\tfunction\thash\tdiscarded_count_upper_bound\n")
        for line in compiler.stderr:
            if line.startswith("pgo-view-counts: "):
                finish_function()
                name = line.split(maxsplit=1)[1].strip()
                maximum, block_counts = 0, []
                continue
            match = count.search(line) if name and line.startswith(" - ") else None
            if match:
                value = int(match[1])
                if value:
                    maximum = max(maximum, value)
                    if len(block_counts) < 8:
                        block_counts.append(value)
                continue
            match = discard.search(line)
            if match:
                function, cfg_hash, discarded = match.groups()
                key = "missing" if "no profile data available for function" in line else "mismatched"
                result[key] += 1
                if product.match(function):
                    result[f"product_{key}"] += 1
                if key == "mismatched":
                    result["nonzero_mismatches"] += int(discarded != "0")
                    result["discarded_upper_bound"] += int(discarded)
                lookups.write(f"{key}\t{function}\t{cfg_hash}\t{discarded}\n")
            elif line.strip():
                sys.stderr.write(line)
        finish_function()
    (out / f"diagnostics-{kind}.json").write_text(json.dumps(result, indent=2) + "\n")
    return compiler.returncode


if __name__ == "__main__":
    args = sys.argv[1:]
    kind = argument(args, "--crate-type")
    if (argument(args, "--crate-name") == "litek8s" and kind in {"lib", "bin"}
            and any("profile-use=" in arg for arg in args)):
        sys.exit(record(args, kind))
    os.execv(args[0], args)
