#!/usr/bin/env python3
"""Sample all enabled resident processes and the isolated Linux host together."""
import argparse
import json
import os
import platform
import re
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builds import verify

CORE = {"coordinator", "runner", "connector", "gateway"}
# Keep historical measurement input readable for before/after comparisons.
SITE = CORE | {"verifier", "inventory"}
ROLES = {
    "management": {"coordinator"},
    "trusted-http": {"coordinator", "gateway", "inventory", "litek8s"},
    "separate": SITE,
    "trusted-http-adapter": SITE | {"bridge"},
}


def parse_pids(profile, assignments, extra=()):
    pids = {}
    for assignment in [*assignments, *extra]:
        role, value = assignment.split("=")
        pid = int(value)
        if not re.fullmatch(r"[a-z][a-z0-9-]{0,62}", role) or role in pids or pid in pids.values() or pid < 1:
            raise ValueError("expected one distinct PID per role")
        pids[role] = pid
    if {v.split("=")[0] for v in assignments} != ROLES[profile]:
        raise ValueError("missing or unexpected resident role")
    return pids


def stat(root, pid):
    # comm may contain whitespace, parentheses and newlines.
    fields = (root / str(pid) / "stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[19]), int(fields[11]) + int(fields[12]), int(fields[13]) + int(fields[14])


def sample(root, pid):
    directory = root / str(pid)
    before, _, _ = stat(root, pid)
    pss = next(int(line.split()[1]) for line in (directory / "smaps_rollup").read_text().splitlines()
               if line.startswith("Pss:") and line.endswith(" kB"))
    stamp, ticks, children = stat(root, pid)
    if stamp != before:
        raise ValueError("PID changed during sample")
    return {"startTicks": stamp, "cpuTicks": ticks, "reapedChildTicks": children, "pssKiB": pss}


def host(root):
    counters = (root / "stat").read_text().splitlines()[0].split()
    if counters[0] != "cpu" or len(counters) < 9:
        raise ValueError("incomplete kernel CPU counters")
    # guest and guest_nice are already accounted in user and nice.
    ticks = [int(n) for n in counters[1:9]]
    mem = {k: int(n) for k, n in re.findall(r"^(MemTotal|MemAvailable):\s+(\d+) kB$",
                                            (root / "meminfo").read_text(), re.M)}
    used = mem["MemTotal"] - mem["MemAvailable"]
    if not 0 <= used <= mem["MemTotal"]:
        raise ValueError("invalid host memory counters")
    return {"totalTicks": sum(ticks), "busyTicks": sum(ticks) - ticks[3] - ticks[4], "usedKiB": used}


def frame(start, pids, root=Path("/proc")):
    roles = {name: sample(root, pid) for name, pid in pids.items()}
    counters = host(root)
    return {"elapsed": time.monotonic() - start, "roles": roles, "host": counters}


def host_summary(rows):
    first, last = rows[0]["host"], rows[-1]["host"]
    total = last["totalTicks"] - first["totalTicks"]
    active = last["busyTicks"] - first["busyTicks"]
    # A very short task can finish between two kernel accounting ticks.
    if total < 0 or active < 0 or active > total:
        raise ValueError("invalid host CPU counters")
    used = [r["host"]["usedKiB"] for r in rows]
    return {"medianUsedKiB": statistics.median(used), "peakUsedKiB": max(used),
            "busyPercent": 100 * active / total if total else None}


def summary(rows, hz):
    start, end = rows[0], rows[-1]
    roles = start["roles"].keys()
    elapsed = end["elapsed"] - start["elapsed"]
    if elapsed <= 0 or hz <= 0 or any(r["roles"].keys() != roles for r in rows):
        raise ValueError("invalid sample duration or changed role set")
    cpu, children = {}, {}
    for name in roles:
        stamps = {r["roles"][name]["startTicks"] for r in rows}
        for key, out in [("cpuTicks", cpu), ("reapedChildTicks", children)]:
            ticks = [r["roles"][name][key] for r in rows]
            if len(stamps) != 1 or ticks != sorted(ticks):
                raise ValueError("PID replacement or counter regression")
            out[name] = 100 * (ticks[-1] - ticks[0]) / (elapsed * hz)

    def totals(names):
        return [sum(r["roles"][k]["pssKiB"] for k in names) for r in rows]

    all_pss = totals(roles)
    result = {"seconds": elapsed, "medianPssKiB": statistics.median(all_pss), "peakPssKiB": max(all_pss),
              "medianByRoleKiB": {k: statistics.median(totals([k])) for k in roles},
              "peakByRoleKiB": {k: max(totals([k])) for k in roles},
              "corePercentByRole": cpu, "reapedChildCorePercentByRole": children,
              "corePercent": sum(cpu.values()), "corePercentWithReapedChildren": sum(cpu.values()) + sum(children.values())}
    if CORE <= roles:
        extension = CORE | {"verifier"} | (roles & {"bridge"})
        result["fourRoleMedianPssKiB"] = statistics.median(totals(CORE))
        result["extensionMedianPssKiB"] = statistics.median(totals(extension))
        result["extensionCorePercentWithReapedChildren"] = sum(cpu[k] + children[k] for k in extension)
    if {"coordinator", "gateway", "litek8s"} <= roles and not CORE <= roles:
        # Always report the native server so embedded verification is counted.
        for label, names in [("extension", {"coordinator", "gateway"}),
                             ("withServer", {"coordinator", "gateway", "litek8s"})]:
            result[label + "MedianPssKiB"] = statistics.median(totals(names))
            result[label + "CorePercentWithReapedChildren"] = sum(cpu[k] + children[k] for k in names)
    if "host" in start:
        result["host"] = host_summary(rows)
    return result


def verify_processes(pids, builds, root=Path("/proc")):
    records = {}
    for role, pid in pids.items():
        stamp = stat(root, pid)[0]
        path = root / str(pid) / "exe"
        records[role] = {"startTicks": stamp, **verify(role, path, builds)}
    return records


def window(pids, seconds=300, *, builds):
    if sys.platform != "linux" or seconds < 1:
        raise ValueError("requires a Linux fixture and a positive interval")
    # Keep executable hashing outside the measured CPU and memory windows.
    records = verify_processes(pids, builds)
    start = time.monotonic()
    rows = []
    for second in range(seconds + 1):
        time.sleep(max(0, start + second - time.monotonic()))
        row = frame(start, pids)
        if row["elapsed"] - second >= 1:
            raise ValueError("missed scheduled sample")
        rows.append(row)
    if (verify_processes(pids, builds) != records
            or any(rows[0]["roles"][role]["startTicks"] != record["startTicks"] for role, record in records.items())):
        raise ValueError("process or executable changed during measurement")
    report = summary(rows, os.sysconf("SC_CLK_TCK"))
    return {"machine": platform.machine(), "kernel": platform.release(),
            "pids": pids, "builds": records, "measurements": rows, "summary": report}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=ROLES)
    parser.add_argument("pids", nargs="+", help="role=PID for every mandatory resident role")
    parser.add_argument("--extra", action="append", default=[], help="additional distinct resident role=PID")
    parser.add_argument("--builds", type=Path, required=True, help="verified release manifest from builds.py")
    parser.add_argument("--seconds", type=int, default=300)
    args = parser.parse_args()
    pids = parse_pids(args.profile, args.pids, args.extra)
    builds = json.loads(args.builds.read_bytes())
    if args.profile == "trusted-http" and any(builds.get(k, {}).get("optLevel") != "s"
                                                for k in ("litek8s", "litek8s-actors")):
        raise ValueError("expected matched size-optimized release builds")
    report = window(pids, args.seconds, builds=builds)
    print(json.dumps({"profile": args.profile, **report}))


if __name__ == "__main__":
    main()
