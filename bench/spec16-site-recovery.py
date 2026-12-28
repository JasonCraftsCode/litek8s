"""Recover an encrypted etcd plus local-path application between disposable ARM64 guests.

Start two fresh PGO guests (worker profile). Install the matching litek8s and shim
under /usr/local/bin, and etcd and etcdctl 3.6.5 in ~/core-pgo on both.
"""

import argparse
import json
import os
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
VM = HERE / "vm.sh"
WORK = Path(os.environ.get("BENCH_WORK", ""))
DIR = "/var/lib/litek8s/drill"


def vm(*args, data=None):
    return subprocess.check_output([VM, *args], input=data, timeout=150)


def step(host, name):
    return vm("ssh", host, "cd core-pgo && sudo LITEK8S_SITE_FIXTURE=1 python3 site-recovery.py " + name)


def prepare():
    for host in ("pgo1", "pgo2"):
        for name in ("resource-workload", "resource-sample", "probe", "volume-recovery", "site-recovery"):
            vm("scp", host, HERE / "node" / (name + ".py"), "core-pgo/" + name + ".py")
        step(host, "prepare")
    step("pgo1", "seed")
    return json.loads(step("pgo1", "export"))


def transfer():
    # Separate SSH streams. No archive, Secret or key is saved to the host.
    for name in ("set", "keys"):
        data = vm("ssh", "pgo1", f"sudo tar -C {DIR} -cf - {name}")
        vm("ssh", "pgo2", f"sudo tar -C {DIR} -xf - {name}", data=data)
    vm(
        "ssh",
        "pgo2",
        f"sudo litek8s server recovery verify --set {DIR}/set --key-file {DIR}/keys/backup >/dev/null",
    )
    pid = int((WORK / "vms/pgo1/qemu.pid").read_text())
    cmd = subprocess.check_output(["ps", "-p", str(pid), "-o", "command="], text=True)
    qemu = {"arm64": "qemu-system-aarch64", "amd64": "qemu-system-x86_64"}[os.environ["BENCH_VM_ARCH"]]
    if Path(cmd.split()[0]).name != qemu or str(WORK / "vms/pgo1/") + "/" not in cmd:
        raise RuntimeError("expected private source VM on the selected architecture")
    start = time.monotonic()
    vm("down", "pgo1")
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return start
    raise RuntimeError("source VM still running")


def finish(source, start, evidence):
    dest = json.loads(step("pgo2", "restore"))
    if (
        source["point"]["digest"] != dest["digest"]
        or source["point"]["writer"]["binary"] != dest["reader"]["binary"]
    ):
        raise RuntimeError("unexpected application or binary")
    with evidence.open("x") as out:
        json.dump(dict(source=source, target=dest, fence_to_write_s=time.monotonic() - start), out, indent=2)


def guard(evidence):
    if not WORK.is_absolute() or evidence.exists() or any(k.startswith("BENCH_HOST_") for k in os.environ):
        raise RuntimeError("use local disposable guests and a new result file")
    for host in ("pgo1", "pgo2"):
        folder = WORK / "vms" / host
        if (folder / "target").exists() or not (folder / "qemu.pid").is_file():
            raise RuntimeError("missing local VM")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vms", required=True, action="store_true")
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    guard(args.evidence)
    finish(prepare(), transfer(), args.evidence)
