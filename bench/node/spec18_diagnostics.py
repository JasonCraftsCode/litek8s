"""Optional observers for the disposable single-node Linux guest only."""
import ctypes
from contextlib import contextmanager
import os
from pathlib import Path
import re
import struct
import time

OPEN = 0x20
CLOSE_NOWRITE = 0x10
INVALID = 0x4000 | 0x8000 | 0x400 | 0x800  # overflow, ignored, delete-self, move-self
EVENT = struct.Struct("iIII")


def directory_events(data):
    opens = closes = 0
    offset = 0
    while offset < len(data):
        _, mask, _, length = EVENT.unpack_from(data, offset)
        offset += EVENT.size + length
        if offset > len(data) or mask & INVALID:
            raise RuntimeError("lost directory observation")
        # Ignore children such as owner markers.
        if length == 0:
            opens += bool(mask & OPEN)
            closes += bool(mask & CLOSE_NOWRITE)
    return opens, closes


@contextmanager
def registry(report, path=Path("/var/lib/kubelet/plugins_registry")):
    # Observe directory opens independently on A and B. Request close events
    # too, to separate successive OPEN records in the inotify queue.
    if not path.is_dir():
        report["registry"] = {"unavailable": "registry directory absent"}
        yield
        if path.exists():
            raise RuntimeError("registry appeared during the quiet window")
        return
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "cannot create registry observer")
    try:
        mask = OPEN | CLOSE_NOWRITE | 0x400 | 0x800 | 0x01000000  # IN_ONLYDIR
        if libc.inotify_add_watch(fd, os.fsencode(path), mask) < 0:
            raise OSError(ctypes.get_errno(), "cannot observe registry")
        yield
        opens = closes = 0
        while True:
            try:
                data = os.read(fd, 65536)
            except BlockingIOError:
                break
            if not data:
                raise RuntimeError("registry observer closed early")
            seen, done = directory_events(data)
            opens += seen
            closes += done
        # Concurrent identical events can coalesce, so identify this
        # independently observed count separately from a source counter.
        report["registry"] = {"opens": opens, "closes": closes}
    finally:
        os.close(fd)


def histogram_counts(source):
    match = re.search(r"Totals:\s*Hits:\s*(\d+)\s+Entries:\s*\d+\s+Dropped:\s*(\d+)", source)
    if not match:
        raise ValueError("unknown tracefs histogram format")
    if int(match[2]):
        raise RuntimeError("scheduler trace lost events")
    return int(match[1])


@contextmanager
def wakeups(report, pid, root=Path("/sys/kernel/tracing/instances")):
    # Count successful sched_wakeup events for the target TIDs. The task
    # executing the tracepoint can be a different process, so filter pid
    # (the woken task), never common_pid. Do not enable the global trace.
    tasks = Path("/proc") / str(pid) / "task"
    tids = {int(t.name) for t in tasks.iterdir()}
    instance = root / f"spec18-{os.getpid()}"
    event = instance / "events/sched/sched_wakeup"
    trigger = event / "trigger"
    expression = "hist:keys=pid if " + " || ".join(f"pid=={t}" for t in sorted(tids))
    try:
        instance.mkdir()
    except OSError as error:
        report["scheduler"] = {"unavailable": f"tracefs instance: {error.strerror}"}
        yield
        return
    try:
        try:
            trigger.write_text(expression + "\n")
        except OSError as error:
            report["scheduler"] = {"unavailable": f"sched_wakeup histogram: {error.strerror}"}
            yield
            return
        start = time.monotonic()
        try:
            yield
            elapsed = time.monotonic() - start
            if tids != {int(t.name) for t in tasks.iterdir()}:
                report["scheduler"] = {"unavailable": "thread inventory changed"}
                return
            try:
                count = histogram_counts((event / "hist").read_text())
            except (ValueError, OSError) as error:
                report["scheduler"] = {"unavailable": str(error)}
                return
            report["scheduler"] = dict(wakeups=count, threads=len(tids), elapsed_s=elapsed,
                                       wakeups_per_s=count / elapsed)
        finally:
            trigger.write_text("!" + expression + "\n")
    finally:
        instance.rmdir()
