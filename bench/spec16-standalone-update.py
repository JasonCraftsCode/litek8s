#!/usr/bin/env python3
"""Apply a pinned Ubuntu kernel update to one empty local os16 VM, outside Kubernetes."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "examples/fleet"
VERSION = "6.8.0-163.163"
KERNEL = "6.8.0-163-generic"
GUEST = "os16"


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def ssh(command, timeout=20):
    return subprocess.check_output([ROOT / "bench/vm.sh", "ssh", GUEST, "set -eu; " + command],
                                   text=True, timeout=timeout).strip()


def inventory():
    raw = ssh("""test "$(hostname)" = os16; test "$(uname -m)" = aarch64
        . /etc/os-release; test "$ID" = ubuntu; test "$VERSION_ID" = 24.04
        test ! -e /etc/kubernetes; test ! -x /usr/local/bin/litek8s
        if pgrep -x litek8s >/dev/null; then exit 1; fi
        systemctl is-active --quiet ssh.service
        cat /etc/machine-id /proc/sys/kernel/random/boot_id
        uname -r; dpkg-query -W -f='${Version}' linux-image-virtual""")
    machine, boot, kernel, package = raw.splitlines()
    require(re.fullmatch(r"[0-9a-f]{32}", machine) and re.fullmatch(r"[0-9a-f-]{36}", boot), "missing host identity")
    return dict(machineId=machine, nodeName=GUEST, online=True, membership="standalone", revision=1,
                bootId=boot, kernel=kernel, package=package, desiredOS=KERNEL, confirmedAt=time.time())


def run(output):
    work = Path(os.environ["BENCH_WORK"])
    guest = work / "vms" / GUEST
    require(work.is_absolute() and (guest / "disk.qcow2").is_file() and (guest / "qemu.pid").is_file()
            and not (guest / "target").exists() and not os.getenv("BENCH_HOST_os16"), "local fixture required")
    output.mkdir(mode=0o700)
    state = output / "journal"
    state.mkdir(mode=0o700)
    os.environ.update(LITEK8S_HOME=str(work / "home"), KUBECONFIG="/dev/null", DOCKER_HOST="unix:///unused")
    before = inventory()
    require((before["kernel"], before["package"]) == ("6.8.0-147-generic", "6.8.0-147.147"), "unexpected base image")
    host, plan, event = (output / name for name in ("host.json", "plan.json", "event.json"))
    host.write_text(json.dumps(before))
    with plan.open("x") as out:
        subprocess.run([sys.executable, TOOLS / "planner.py", host, "kernel", "1", "maintenance"],
                       stdout=out, check=True, timeout=10)
    require(json.loads(plan.read_text())["next"] == "ReviewHostMaintenanceWindow", "planner held update")

    def progress(*args):
        return json.loads(subprocess.check_output([sys.executable, TOOLS / "checkpoint.py", state, *args], timeout=10))

    require(progress(plan, "--inventory", host)["phase"] == "Maintenance", "wrong phase")
    # Only use packages downloaded through the guest's signed Ubuntu package index.
    command = "install --only-upgrade --no-install-recommends --no-remove -y linux-image-virtual=" + VERSION
    ssh("sudo apt-get --download-only " + command, 180)
    require(inventory()["bootId"] == before["bootId"], "unexpected restart")
    started = time.monotonic()
    ssh("sudo env DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l apt-get --no-download " + command, 420)
    staged = inventory()
    require(staged["machineId"] == before["machineId"] and staged["bootId"] == before["bootId"]
            and staged["package"] == VERSION and staged["kernel"] == before["kernel"], "unexpected staged update")
    ssh(f"sudo test -s /boot/vmlinuz-{KERNEL}; sudo test -s /boot/initrd.img-{KERNEL}; "
        "sudo systemd-run --quiet --on-active=2s systemctl reboot")
    restart = time.monotonic()
    while time.monotonic() - restart < 180:
        time.sleep(3)
        try:
            after = inventory()
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            continue
        if after["bootId"] != before["bootId"]:
            break
    else:
        raise RuntimeError("new boot did not report")
    require(after["kernel"] == KERNEL and after["package"] == VERSION and after["machineId"] == before["machineId"],
            "kernel or machine mismatch")
    ssh("systemctl is-system-running --wait | grep -qx running; mountpoint -q /var/lib/litek8s", 60)
    event.write_text(json.dumps(dict(after, phase="Maintenance", clusterId=None, nodeUid=None, windowApproved=True,
                                     healthy=True, operationId="kernel", generation=1, os=after["kernel"])))
    completed = progress(event)
    require(completed["phase"] == "Complete" and len(completed["history"]) == 1 and progress(event) == completed,
            "lost completion or duplicate evidence")
    return {"before": before["kernel"], "after": after["kernel"], "verifiedNewBoot": True, "machinePreserved": True,
            "installSeconds": restart - started, "restartAndCheckSeconds": time.monotonic() - restart,
            "phase": completed["phase"], "historyEvents": len(completed["history"])}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vm", required=True, action="store_true")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.output), indent=2))
