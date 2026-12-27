"""Collect guest resource counters on a fixed monotonic sampling schedule."""

import argparse
import json
import os
import subprocess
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
    result = {
        "pid": pid,
        "start_ticks": int(stat[19]),
        "cpu_ticks": int(stat[11]) + int(stat[12]),
        "pss_kib": int(rollup["Pss:"].split()[0]),
    }
    for key in ("Pss_Anon", "Pss_File"):
        if key + ":" in rollup:
            result[key.lower() + "_kib"] = int(rollup[key + ":"].split()[0])
    return result


def main_process(pid):
    result = process(pid)
    base = Path("/proc", str(pid))
    try:
        for line in (base / "status").read_text().splitlines():
            if line.startswith("Threads:"):
                result["threads"] = int(line.split()[1])
    except OSError:
        pass
    try:
        result["fds"] = sum(1 for _ in (base / "fd").iterdir())
    except OSError:
        pass
    return result


def server_metrics():
    from probe import kube

    url = "https://127.0.0.1:6443"
    wanted = {"litek8s_store_history_bytes", "litek8s_agent_streams",
              "litek8s_tsdb_series", "litek8s_tsdb_index_bytes"}
    lines = kube(url, "GET", "/metrics", raw=True).decode().splitlines()
    result = {parts[0]: int(float(parts[1])) for line in lines
              if (parts := line.split()) and parts[0] in wanted}
    # Current releases publish TSDB gauges in the self-scrape. Read the
    # underlying local stats directly so we don't lag a scrape interval.
    if not {"litek8s_tsdb_series", "litek8s_tsdb_index_bytes"} <= result.keys():
        store = kube(url, "GET", "/litek8s/v1/observability")["store"]
        result.update(litek8s_tsdb_series=store["series"], litek8s_tsdb_index_bytes=store["index_bytes"])
    if wanted != result.keys():
        raise RuntimeError(f"missing server metrics: {wanted - result.keys()}")
    return result


def live_shims():
    try:
        members = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs").read_text().split()
    except FileNotFoundError:
        # The shim cgroup may not have been created yet on an empty node.
        return {}
    shims = {}
    for pid in sorted(set(map(int, members))):
        try:
            if Path("/proc", str(pid), "cmdline").read_bytes().split(b"\0")[1:2] == [b"crun-shim"]:
                shims[pid] = process(pid)
        except (FileNotFoundError, ProcessLookupError):
            # Short-lived children can exit between cgroup and /proc reads.
            continue
    return shims


def sample(unit, node, role, phase, duration, starts_at, require_resident_shim=False, checkpoint_seconds=0,
           resident_pid=None):
    pid = int(property_of(unit, "MainPID"))
    group = Path("/sys/fs/cgroup") / property_of(unit, "ControlGroup").lstrip("/")
    shims = live_shims()
    if pid <= 1:
        raise RuntimeError(f"{node} missing main process, got {pid=}")
    if require_resident_shim and len(shims) != 1:
        raise RuntimeError(f"{node} expected one resident shim, got {len(shims)}")
    resident = next(iter(shims.values())) if len(shims) == 1 else None
    if resident_pid is not None:
        resident = shims.get(resident_pid)
        if resident is None:
            raise RuntimeError(f"{node} missing resident shim {resident_pid}")
    clock_ticks = os.sysconf("SC_CLK_TCK")
    start = time.monotonic_ns() + (int(starts_at) - time.time_ns())
    if start <= time.monotonic_ns():
        raise RuntimeError(f"{node} missed the scheduled sampling start")
    for tick in range(int(duration) + 1):
        deadline = start + tick * 1_000_000_000
        time.sleep(max(0, (deadline - time.monotonic_ns()) / 1e9))
        counters = fields(group / "cpu.stat")
        shims = live_shims()
        shim = shims.get(resident["pid"]) if resident else None
        if shim and shim["start_ticks"] != resident["start_ticks"]:
            shim = None
        if (require_resident_shim or resident_pid is not None) and shim is None:
            raise RuntimeError(f"{node} resident shim exited or restarted during {phase}")
        row = {
            "node": node, "role": role, "phase": phase, "tick": tick,
            "utc_ns": time.time_ns(), "monotonic_ns": time.monotonic_ns(),
            "clock_ticks_per_second": clock_ticks,
            "process": main_process(pid), "shim": shim,
            "shims": list(shims.values()),
            "mem_available_kib": int(fields(Path("/proc/meminfo"))["MemAvailable:"].split()[0]),
            "service": {
                "memory_bytes": int((group / "memory.current").read_text()),
                "cpu_usec": int(counters["usage_usec"]),
                "memory_events": fields(group / "memory.events"),
            },
        }
        for key in ("pss_kib", "pss_anon_kib", "pss_file_kib"):
            if all(key in s for s in shims.values()):
                row["shims_" + key] = sum(s[key] for s in shims.values())
        if checkpoint_seconds and (tick % checkpoint_seconds == 0 or tick == int(duration)):
            row["checkpoint"] = True
            if role != "worker":
                row["metrics"] = server_metrics()
        print(json.dumps(row), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("unit", "node", "role", "phase"):
        parser.add_argument(name)
    parser.add_argument("duration", type=int)
    parser.add_argument("starts_at", type=int)
    resident = parser.add_mutually_exclusive_group()
    resident.add_argument("--require-resident-shim", action="store_true",
                          help="Require exactly one initial shim and track its identity throughout the window")
    resident.add_argument("--resident-pid", type=int, help="Track this resident even if other shims remain")
    parser.add_argument("--checkpoint-seconds", type=int, default=0)
    sample(**vars(parser.parse_args()))
