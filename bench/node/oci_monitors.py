#!/usr/bin/env python3
"""Spec 16g. Run lifecycle only in a fresh, disposable Linux small-host VM."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import time

CGROUP = Path("/sys/fs/cgroup")
PROC = Path("/proc")
KINDS = ("standalone", "bundled", "conmon", "conmon-rs")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def wait(check, message, timeout=90):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if value := check():
            return value
        time.sleep(.25)
    raise RuntimeError(message)


def counter(path, name):
    return int(next(line.split()[1] for line in path.read_text().splitlines()
                    if line.split()[0] == name))


def sample(kind, shape, pids, stage):
    """Count a shared executable once, even across the pause and app processes."""
    require(pids and len(set(pids)) == len(pids), "missing or duplicate monitor PID")
    rows, retained = [], {}
    for pid in pids:
        proc = PROC / str(pid)
        exe = proc / "exe"
        st = exe.stat()
        path = os.readlink(exe)
        if path.endswith(" (deleted)"):
            retained[st.st_dev, st.st_ino] = st.st_size
        stat = (proc / "stat").read_text().rsplit(")", 1)[1].split()
        rows.append(dict(pid=pid, startTicks=int(stat[19]), path=path, inode=st.st_ino, device=st.st_dev, bytes=st.st_size,
                         pssKiB=counter(proc / "smaps_rollup", "Pss:"),
                         cpuTicks=sum(map(int, stat[11:13]))))
    group = CGROUP / (PROC / str(pids[0]) / "cgroup").read_text().strip().split("0::", 1)[1].lstrip("/")
    return dict(kind=kind, shape=shape, stage=stage, time=time.time(), processes=rows,
                retainedBytes=sum(retained.values()), pssKiB=sum(p["pssKiB"] for p in rows),
                group=str(group), groupBytes=int((group / "memory.current").read_text()),
                memAvailableKiB=counter(PROC / "meminfo", "MemAvailable:"))


def emit(row):
    print(json.dumps(row), flush=True)


def idle(kind, shape, pids, stage):
    for _ in range(16):
        emit(sample(kind, shape, pids, stage))
        time.sleep(1)


def frame(kind, body):
    return struct.pack("!BI", kind, len(body)) + body


def terminal(bundle, command):
    path = f"/run/litek8s/console/attach-{bundle.name}.sock"
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(8)
        client.connect(path)
        client.sendall(frame(2, b"37 91") + frame(0, command + b"\n"))
        data = b""
        with client.makefile("rb") as stream:
            while b"37 91" not in data:
                channel, length = struct.unpack("!BI", stream.read(5))
                require(channel == 1 and 0 < length <= 65536, "invalid TTY output")
                data += stream.read(length)


def pod(name, count):
    command = """yes 0123456789 | head -c 90000
echo ready
while read -r action; do
    stty size
    case "$action" in
        restart) echo previous-attempt; exit 37 ;;
        oom) exec awk 'BEGIN { x="abcd"; while(1) x=x x }' ;;
    esac
done"""
    return {"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name},
            "spec": {"shareProcessNamespace": count > 1, "terminationGracePeriodSeconds": 1,
                     "containers": [{"name": f"c{i}", "image": "busybox:1.36", "stdin": True,
                                     "tty": True, "command": ["sh", "-c", command],
                                     "resources": {"limits": {"memory": "24Mi"}}} for i in range(count)]}}


class Fixture:
    def __init__(self, root, images=None):
        self.root = root
        self.runtime = root / "n/crun"
        self.images = images
        if images is not None:
            self.runtime.mkdir(parents=True)
            (self.runtime / "images").symlink_to(images.resolve())
        self.config = root / "k"
        self.binary = root / "litek8s"
        self.process = None

    def k(self, *args, data=None):
        proc = subprocess.run(["kubectl", "--kubeconfig", self.config, "--cache-dir", self.root / "cache",
                               "--server=https://127.0.0.1:6443", *args], text=True, input=data,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=100)
        require(proc.returncode == 0, proc.stderr)
        return proc.stdout

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            self.process.wait(timeout=30)

    def install(self, release):
        for name in ("litek8s-shim", "litek8s"):
            shutil.copy2(release / name, self.root / "new")
            os.replace(self.root / "new", self.root / name)
        self.stop()
        with (self.root / "server.log").open("ab") as log:
            self.process = subprocess.Popen(
                [self.binary, "apiserver", "--listen", "127.0.0.1:6443", "--node-dir", self.root / "n",
                 "--data-dir", self.root / "a", "--kubeconfig", self.config, "--runtime", "crun"],
                stdout=log, stderr=log, env=dict(os.environ, LITEK8S_HOME=str(self.root / "home"),
                                               LITEK8S_CONTAINER_LOG_MAX_SIZE="64Ki"))

        def ready():
            require(self.process.poll() is None, f"agent failed, see {self.root}/server.log")
            if not self.config.is_file():
                return False
            try:
                return self.k("get", "--raw=/readyz").strip() == "ok"
            except RuntimeError:
                return False

        wait(ready, "agent failed to restart")
        require(os.path.samefile(PROC / str(self.process.pid) / "exe", self.binary), "server inode changed")

    def status(self, name):
        return json.loads(self.k("get", "pod", name, "-o", "json"))["status"].get("containerStatuses", [])

    def running(self, name, count):
        self.k("wait", "--for=condition=Ready", f"pod/{name}", "--timeout=90s")
        status = sorted(self.status(name), key=lambda c: c["name"])
        require(len(status) == count and all("running" in c["state"] for c in status), "missing running attempt")
        return [self.runtime / "containers" / c["containerID"].split("://")[-1] for c in status]

    def owner(self, bundle):
        owner = json.loads((bundle / "monitor.json").read_text())
        require(owner["monitor"] == {"kind": "standalone", "version": 1}, "unexpected backend")
        proc = owner["process"]
        pid = proc["pid"]
        exe = (PROC / str(pid) / "exe").stat()
        ticks = int((PROC / str(pid) / "stat").read_text().rsplit(")", 1)[1].split()[19])
        require((exe.st_dev, exe.st_ino, ticks) == (proc["device"], proc["inode"], proc["startTicks"]),
                "stale monitor PID")
        return pid

    def create(self, name, count):
        workload = pod(name, count)
        if self.images is not None:
            from probe import busybox_image
            for container in workload["spec"]["containers"]:
                container.update(image=busybox_image(os.uname().machine), imagePullPolicy="Never")
        self.k("create", "-f", "-", data=json.dumps(workload))
        bundles = self.running(name, count)
        for bundle in bundles:
            wait(lambda: (bundle / "log.1").exists() and "ready" in (bundle / "log").read_text(), "rotation failed")
            require(os.path.samefile(PROC / str(self.owner(bundle)) / "exe", self.root / "litek8s-shim"),
                    "new attempt used older executable")
        return bundles

    def restarted(self, old, code, reason=None):
        def check():
            current = next(c for c in self.status("multi") if c["name"] == "c0")
            last = current.get("lastState", {}).get("terminated", {})
            return (last.get("exitCode") == code and (not reason or last.get("reason") == reason)
                    and "running" in current["state"] and not current["containerID"].endswith(old.name))
        wait(check, f"missing restart after exit {code}", timeout=180)
        return self.running("multi", 2)[0]

    def run(self, releases):
        self.install(releases[0])
        single, = self.create("single", 1)
        idle("standalone", "single", [self.owner(single)], "base")
        self.k("delete", "pod", "single", "--wait=true")
        app, peer = self.create("multi", 2)
        terminal(app, b"restart")
        app = self.restarted(app, 37)
        sandbox = self.runtime / "sandboxes" / json.loads((app / "meta.json").read_text())["sandbox"]
        owners = [self.owner(b) for b in (app, peer, sandbox)]
        for stage, release in zip(("base", "upgrade-1", "upgrade-2", "rollback"),
                                  [*releases, releases[0]], strict=True):
            if stage != "base":
                self.install(release)
            require(self.running("multi", 2) == [app, peer], "container IDs changed")
            require([self.owner(b) for b in (app, peer, sandbox)] == owners, "monitor replaced")
            terminal(app, b"size")
            require("ready" in self.k("logs", "multi", "-c", "c0"), "missing current logs")
            require("previous-attempt" in self.k("logs", "multi", "-c", "c0", "--previous"), "missing previous logs")
            self.k("exec", "multi", "-c", "c1", "--", "sh", "-ec",
                   "sleep 1 </dev/null >/dev/null 2>&1 & echo $! >/tmp/orphan")
            time.sleep(2)
            self.k("exec", "multi", "-c", "c1", "--", "sh", "-ec", "test ! -e /proc/$(cat /tmp/orphan)")
            idle("standalone", "multi", owners, stage)
        self.create("rollback", 1)
        terminal(app, b"oom")
        app = self.restarted(app, 137, "OOMKilled")
        cgroup = CGROUP / json.loads((app / "meta.json").read_text())["cgroup"].lstrip("/")
        pid = self.owner(app)
        fd = os.pidfd_open(pid)
        try:
            require(self.owner(app) == pid, "monitor changed before kill")
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        finally:
            os.close(fd)
        self.restarted(app, 255)
        require(not (app / "rootfs").is_mount() and not cgroup.exists() and
                not (Path("/run/litek8s/crun") / app.name).exists(), "monitor cleanup incomplete")
        self.k("delete", "pod", "multi", "rollback", "--wait=true")
        wait(lambda: not list((self.runtime / "containers").iterdir()) and not sandbox.exists(), "bundles remain")
        emit(dict(result="passed", checks=["rotation", "attach", "resize", "reap", "adopt", "previous",
                                          "rollback", "exit", "oom", "death", "cleanup"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    reader = sub.add_parser("sample")
    reader.add_argument("kind", choices=KINDS)
    reader.add_argument("shape", choices=("single", "multi"))
    reader.add_argument("stage")
    reader.add_argument("pids", nargs="+", type=int)
    run = sub.add_parser("lifecycle")
    run.add_argument("--disposable-vm", required=True, action="store_true")
    run.add_argument("--images", type=Path, help="disposable local image cache with pinned BusyBox")
    run.add_argument("release", type=Path, nargs=3, help="three directories containing a matching v1 binary pair")
    args = parser.parse_args()
    if args.command == "sample":
        idle(args.kind, args.shape, args.pids, args.stage)
        return
    require(os.geteuid() == 0 and (CGROUP / "cgroup.controllers").exists(), "need root and cgroup v2")
    require(not (CGROUP / "litek8s").exists() and not Path("/run/litek8s").exists(), "need a fresh VM")
    require(not os.getenv("DOCKER_HOST") and not os.getenv("KUBECONFIG"), "unset external cluster clients")
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 6443))
    if args.images is not None:
        require((args.images / "refs.json").is_file(), "missing offline images")
    digests = []
    for release in args.release:
        pair = {}
        for name in ("litek8s", "litek8s-shim"):
            file = release / name
            require(os.access(file, os.X_OK), f"missing executable: {file}")
            with file.open("rb") as stream:
                digest = hashlib.sha256()
                for chunk in iter(lambda: stream.read(1 << 20), b""):
                    digest.update(chunk)
                pair[name] = digest.hexdigest()
        digests.append(pair)
    require(len({p["litek8s"] for p in digests}) == 3, "need three distinct builds")
    fixture = Fixture(Path(tempfile.mkdtemp(prefix="oci-", dir="/tmp")), args.images)
    emit(dict(directory=str(fixture.root), releases=[str(r) for r in args.release], digests=digests,
              ticks=os.sysconf("SC_CLK_TCK")))
    try:
        fixture.run(args.release)
    finally:
        fixture.stop()


if __name__ == "__main__":
    main()
