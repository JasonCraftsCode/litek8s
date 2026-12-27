"""Stream one-second process samples from a disposable spec12 bundled guest."""
import json
import os
from pathlib import Path
import time


def processes():
    paths = {str((Path("/var/lib/spec12") / name).resolve()): name for name in ("kube", "litek8s-shim")}
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            role = paths.get(os.readlink(exe))
            if not role:
                continue
            proc = exe.parent
            fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
            pss = next(row for row in (proc / "smaps_rollup").read_text().splitlines() if row.startswith("Pss:"))
            # A reused PID or a concurrent exec invalidates this measurement.
            if (proc / "stat").read_text().rsplit(")", 1)[1].split()[19] != fields[19] or paths.get(os.readlink(exe)) != role:
                raise RuntimeError("process identity changed during sampling")
            yield {"pid": int(proc.name), "start_ticks": int(fields[19]), "role": role,
                   "cpu_ticks": int(fields[11]) + int(fields[12]), "pss_kib": int(pss.split()[1])}
        except (FileNotFoundError, ProcessLookupError):
            # Short-lived clients and monitors can exit between two reads.
            continue


if __name__ == "__main__":
    if os.geteuid() or not Path("/var/lib/spec12/kube").is_file():
        raise RuntimeError("run as root in a bundled spec12 VM")
    start = time.monotonic()
    for i in range(360):
        time.sleep(max(0, start + i - time.monotonic()))
        rows = list(processes())
        if not any(row["role"] == "kube" for row in rows):
            raise RuntimeError("no bundled server or agent")
        print(json.dumps({"utc": time.time(), "monotonic_ns": time.monotonic_ns(),
                          "clock_ticks_per_second": os.sysconf("SC_CLK_TCK"), "processes": rows}), flush=True)
