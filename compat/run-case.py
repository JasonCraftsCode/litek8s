"""Run a corpus case in a process group that can be timed out as a unit."""

import os
import subprocess
import sys
import tempfile

from process_group import run_group


def remove_namespaces(namespace, registry):
    registry.seek(0)
    peers = dict.fromkeys(name for name in registry.read().splitlines()
                          if name.startswith(f"{namespace}-"))
    try:
        subprocess.run(
            ["kubectl", "--request-timeout=5s", "delete", "namespace", namespace, *peers,
             "--wait=false", "--ignore-not-found"],
            timeout=6, start_new_session=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.TimeoutExpired):
        pass


def main():
    tiers, case, timeout, path, *flags = sys.argv[1:]
    script = 'source "$COMPAT_DIR/lib.sh"; load_cases "$1"; "t_$CASE_ID"'
    with open(path, "w") as log, tempfile.NamedTemporaryFile(mode="r") as registry:
        env = {**os.environ, "CASE_ID": case}
        cleanup = None
        if flags == ["--cleanup"]:
            env["COMPAT_NAMESPACE_LIST"] = registry.name
            namespace = f"compat-{case.replace('_', '-')}"

            def cleanup():
                remove_namespaces(namespace, registry)

        try:
            code = run_group(
                ["bash", "-eo", "pipefail", "-c", script, "compat-case", tiers],
                env=env, stdout=log, stderr=subprocess.STDOUT,
                timeout=int(timeout), on_exit=cleanup,
            )
            status = "pass" if code == 0 else "fail"
        except subprocess.TimeoutExpired:
            status = "timeout"
    print(status)


if __name__ == "__main__":
    main()
