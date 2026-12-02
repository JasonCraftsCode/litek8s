"""Run a corpus case in a process group that can be timed out as a unit."""

import os
import subprocess
import sys

from process_group import run_group


def remove_namespace(case):
    namespace = f"compat-{case.replace('_', '-')}"
    try:
        subprocess.run(
            ["kubectl", "--request-timeout=5s", "delete", "namespace", namespace,
             "--wait=false", "--ignore-not-found"],
            timeout=6, start_new_session=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.TimeoutExpired):
        pass


def main():
    tiers, case, timeout, path, *flags = sys.argv[1:]
    cleanup = (lambda: remove_namespace(case)) if flags == ["--cleanup"] else None
    script = 'source "$COMPAT_DIR/lib.sh"; load_cases "$1"; "t_$CASE_ID"'
    with open(path, "w") as log:
        try:
            code = run_group(
                ["bash", "-eo", "pipefail", "-c", script, "compat-case", tiers],
                env={**os.environ, "CASE_ID": case}, stdout=log, stderr=subprocess.STDOUT,
                timeout=int(timeout), on_exit=cleanup,
            )
            status = "pass" if code == 0 else "fail"
        except subprocess.TimeoutExpired:
            status = "timeout"
    print(status)


if __name__ == "__main__":
    main()
