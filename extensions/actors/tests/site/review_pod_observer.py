"""Guest-side observer for verified release Pods. No SDK self-reporting."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from threading import Event

PERIOD_MS = 25
SCOPE = "worker-pod-cgroup-v2-eth0-tx-sampled"


def sample(root, proc, rows):
    # The cgroup path is the Pod UID normalized by litek8s. Observe all Pods
    # until the independent Kubernetes observation identifies the worker.
    for group in root.glob("pod*"):
        row = rows.setdefault(group.name, {"cgroup": "/litek8s/" + group.name, "pollMillis": PERIOD_MS})
        try:
            stats = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
            row["cpuUsec"] = int(stats["usage_usec"])
            row["peakBytes"] = int((group / "memory.peak").read_text())
            events = dict(line.split() for line in (group / "cgroup.events").read_text().splitlines())
            if events["populated"] == "0" and "tx" in row:
                row["empty"] = True
            for processes in [group / "cgroup.procs", *group.glob("*/cgroup.procs")]:
                for pid in processes.read_text().split():
                    for line in (proc / pid / "net/dev").read_text().splitlines()[2:]:
                        if line.strip().startswith("eth0:"):
                            row["tx"] = int(line.split(":")[-1].split()[8])
        except (FileNotFoundError, ProcessLookupError):
            # Process exit and teardown race procfs and cgroup reads.
            continue


def report(rows, uid):
    name = "pod" + uid.replace("-", "_")
    row = rows[name]
    if (not row.get("empty") or min(row["cpuUsec"], row["peakBytes"], row["tx"]) <= 0
            or row["cgroup"] != "/litek8s/" + name):
        raise ValueError("missing worker cgroup, exit or network evidence")
    return {"workerObservation": row, "workerResources": {
        "scope": SCOPE, "cpuMillis": (row["cpuUsec"] + 999) // 1000,
        "peakMemoryBytes": row["peakBytes"], "outboundBytes": row["tx"],
    }}


@contextmanager
def observe():
    rows = {}
    stop = Event()

    def capture():
        while not stop.is_set():
            sample(Path("/sys/fs/cgroup/litek8s"), Path("/proc"), rows)
            stop.wait(PERIOD_MS / 1000)

    executor = ThreadPoolExecutor(max_workers=1)
    task = executor.submit(capture)
    try:
        yield rows
    finally:
        stop.set()
        executor.shutdown(wait=False)
        task.result(timeout=2)
