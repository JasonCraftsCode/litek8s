"""Run a corpus case in a process group that can be timed out as a unit."""

import os
import subprocess
import sys

from process_group import run_group


def main():
    tiers, case, timeout, path = sys.argv[1:]
    script = 'source "$COMPAT_DIR/lib.sh"; load_cases "$1"; "t_$CASE_ID"'
    with open(path, "w") as log:
        try:
            code = run_group(
                ["bash", "-eo", "pipefail", "-c", script, "compat-case", tiers],
                env={**os.environ, "CASE_ID": case}, stdout=log, stderr=subprocess.STDOUT,
                timeout=int(timeout),
            )
            status = "pass" if code == 0 else "fail"
        except subprocess.TimeoutExpired:
            status = "timeout"
    print(status)


if __name__ == "__main__":
    main()
