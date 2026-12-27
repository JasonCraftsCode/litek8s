"""Collect guest resource counters on a fixed monotonic sampling schedule."""

import json
import os
import subprocess
import sys
import time
from pathlib import Path


def fields(path):
    return dict(line.split(maxsplit=1) for line in path.read_text().splitlines())


def property_of(unit, key):
    return subprocess.check_output(
        ["systemctl", "show", unit, "-p", key, "--value"], text=True
    ).strip()


def process(pid):
    base = Path("/proc", str(pid))
    stat = (base / "stat").read_text().rsplit(")", 1)[1].split()
    rollup = fields(base / "smaps_rollup")
    return {
        "pid": pid,
        "start_ticks": int(stat[19]),
        "cpu_ticks": int(stat[11]) + int(stat[12]),
        "pss_kib": int(rollup["Pss:"].split()[0]),
        "pss_anon_kib": int(rollup["Pss_Anon:"].split()[0]),
        "pss_file_kib": int(rollup["Pss_File:"].split()[0]),
    }


def live_shims():
    members = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs").read_text().split()
    shims = {}
    for pid in sorted(set(map(int, members))):
        try:
            if Path("/proc", str(pid), "cmdline").read_bytes().split(b"\0")[1:2] == [b"crun-shim"]:
                shims[pid] = process(pid)
        except (FileNotFoundError, ProcessLookupError):
            # Short-lived children can exit between cgroup and /proc reads.
            continue
    return shims


def sample(unit, node, role, phase, duration, starts_at):
    pid = int(property_of(unit, "MainPID"))
    group = Path("/sys/fs/cgroup") / property_of(unit, "ControlGroup").lstrip("/")
    shims = live_shims()
    if pid <= 1 or len(shims) != 1:
        raise RuntimeError(f"{node} expected one main process and one resident shim, got {pid=} {shims=}")
    resident, = shims.values()
    clock_ticks = os.sysconf("SC_CLK_TCK")
    start = time.monotonic_ns() + (int(starts_at) - time.time_ns())
    if start <= time.monotonic_ns():
        raise RuntimeError(f"{node} missed the scheduled sampling start")
    for tick in range(int(duration) + 1):
        deadline = start + tick * 1_000_000_000
        time.sleep(max(0, (deadline - time.monotonic_ns()) / 1e9))
        counters = fields(group / "cpu.stat")
        shims = live_shims()
        shim = shims.get(resident["pid"])
        if shim is None or shim["start_ticks"] != resident["start_ticks"]:
            raise RuntimeError(f"{node} resident shim exited or restarted during {phase}")
        row = {
            "node": node, "role": role, "phase": phase, "tick": tick,
            "utc_ns": time.time_ns(), "monotonic_ns": time.monotonic_ns(),
            "clock_ticks_per_second": clock_ticks,
            "process": process(pid), "shim": shim,
            "shims": list(shims.values()),
            "shims_pss_kib": sum(s["pss_kib"] for s in shims.values()),
            "mem_available_kib": int(fields(Path("/proc/meminfo"))["MemAvailable:"].split()[0]),
            "service": {
                "memory_bytes": int((group / "memory.current").read_text()),
                "cpu_usec": int(counters["usage_usec"]),
                "memory_events": fields(group / "memory.events"),
            },
        }
        print(json.dumps(row), flush=True)


if __name__ == "__main__":
    sample(*sys.argv[1:])
