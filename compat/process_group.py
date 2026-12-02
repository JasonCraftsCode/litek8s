"""Run a subprocess in its own session and stop the group on exit."""

import os
import signal
import subprocess
import time


def signal_group(pid, sig):
    try:
        os.killpg(pid, sig)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        if sig != 0:
            raise
        # Darwin can return EPERM while the group is exiting.
        return True


def stop_group(process, grace):
    if signal_group(process.pid, signal.SIGTERM):
        deadline = time.monotonic() + grace
        while True:
            process.poll()
            if not signal_group(process.pid, 0):
                break
            if time.monotonic() >= deadline:
                signal_group(process.pid, signal.SIGKILL)
                break
            time.sleep(0.05)
    process.wait()


def run_group(args, *, timeout=None, grace=1, on_exit=None, **kwargs):
    received = None

    def interrupt(signum, _frame):
        nonlocal received
        received = received or signum

    # Defer cancellation through Popen so no signal can lose the child handle.
    previous = {sig: signal.signal(sig, interrupt) for sig in (signal.SIGINT, signal.SIGTERM)}
    try:
        with subprocess.Popen(args, start_new_session=True, **kwargs) as process:
            deadline = time.monotonic() + timeout if timeout is not None else None
            try:
                while received is None:
                    remaining = 0.2 if deadline is None else max(0, deadline - time.monotonic())
                    try:
                        return process.wait(timeout=min(0.2, remaining))
                    except subprocess.TimeoutExpired:
                        if deadline is not None and time.monotonic() >= deadline:
                            raise
            finally:
                stop_group(process, grace)
                if on_exit is not None:
                    on_exit()
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)
        if received is not None:
            raise SystemExit(128 + received)
