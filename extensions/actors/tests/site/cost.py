#!/usr/bin/env python3
"""Sample all enabled role PIDs together on an isolated Linux fixture."""
import argparse
import json
import os
import platform
import statistics
import sys
import time
from pathlib import Path

ROLES = {
    "management": {"coordinator"},
    "trusted-http": {"coordinator", "runner", "connector", "gateway"},
    "trusted-http-adapter": {"coordinator", "runner", "connector", "gateway", "bridge"},
}


def parse_pids(profile, assignments):
    pids = {}
    for assignment in assignments:
        role, value = assignment.split("=")
        pid = int(value)
        if role in pids or pid in pids.values() or pid < 1:
            raise ValueError("expected one distinct PID per role")
        pids[role] = pid
    if set(pids) != ROLES[profile]:
        raise ValueError("missing or unexpected resident role")
    return pids


def sample(root, pid):
    directory = root / str(pid)

    def stat():
        # comm may contain whitespace, parentheses and newlines.
        fields = (directory / "stat").read_text().rsplit(")", 1)[1].split()
        return int(fields[19]), int(fields[11]) + int(fields[12])

    before, _ = stat()
    pss = next(int(line.split()[1]) for line in (directory / "smaps_rollup").read_text().splitlines()
               if line.startswith("Pss:") and line.endswith(" kB"))
    stamp, ticks = stat()
    if stamp != before:
        raise ValueError("PID changed during sample")
    return {"startTicks": stamp, "cpuTicks": ticks, "pssKiB": pss}


def summary(rows, hz):
    start, end = rows[0], rows[-1]
    roles = start["roles"].keys()
    elapsed = end["elapsed"] - start["elapsed"]
    if elapsed <= 0 or hz <= 0:
        raise ValueError("invalid sample duration")
    cpu = {}
    for name in roles:
        stamps = {r["roles"][name]["startTicks"] for r in rows}
        ticks = [r["roles"][name]["cpuTicks"] for r in rows]
        if len(stamps) != 1 or ticks != sorted(ticks):
            raise ValueError("PID replacement or counter regression")
        cpu[name] = 100 * (ticks[-1] - ticks[0]) / (elapsed * hz)
    totals = [sum(v["pssKiB"] for v in r["roles"].values()) for r in rows]
    return {"seconds": elapsed, "medianPssKiB": statistics.median(totals), "peakPssKiB": max(totals),
            "medianByRoleKiB": {k: statistics.median(r["roles"][k]["pssKiB"] for r in rows) for k in roles},
            "corePercentByRole": cpu, "corePercent": sum(cpu.values())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=ROLES)
    parser.add_argument("pids", nargs="+", help="role=PID for every enabled resident role")
    parser.add_argument("--seconds", type=int, default=300)
    args = parser.parse_args()
    if sys.platform != "linux" or args.seconds < 1:
        parser.error("requires a Linux fixture and a positive interval")
    pids = parse_pids(args.profile, args.pids)
    start = time.monotonic()
    rows = []
    for second in range(args.seconds + 1):
        time.sleep(max(0, start + second - time.monotonic()))
        roles = {name: sample(Path("/proc"), pid) for name, pid in pids.items()}
        rows.append({"elapsed": time.monotonic() - start, "roles": roles})
    report = summary(rows, os.sysconf("SC_CLK_TCK"))
    print(json.dumps({"profile": args.profile, "machine": platform.machine(), "kernel": platform.release(),
                      "pids": pids, "measurements": rows, "summary": report}))


if __name__ == "__main__":
    main()
