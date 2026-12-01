"""Run a corpus case in a process group that can be timed out as a unit."""

import os
import signal
import subprocess
import sys


def signal_group(pid, sig):
    try:
        os.killpg(pid, sig)
    except ProcessLookupError:
        pass


def stop_group(process):
    signal_group(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=1)
    except subprocess.TimeoutExpired:
        pass
    signal_group(process.pid, signal.SIGKILL)
    process.wait()


def interrupt(signum, _frame):
    raise SystemExit(128 + signum)


def main():
    tiers, case, timeout, path = sys.argv[1:]
    script = 'source "$COMPAT_DIR/lib.sh"; load_cases "$1"; "t_$CASE_ID"'
    signal.signal(signal.SIGINT, interrupt)
    signal.signal(signal.SIGTERM, interrupt)
    with open(path, "w") as log:
        process = subprocess.Popen(
            ["bash", "-eo", "pipefail", "-c", script, "compat-case", tiers],
            env={**os.environ, "CASE_ID": case}, stdout=log, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            status = "pass" if process.wait(timeout=int(timeout)) == 0 else "fail"
        except subprocess.TimeoutExpired:
            status = "timeout"
        finally:
            stop_group(process)
    print(status)


if __name__ == "__main__":
    main()
