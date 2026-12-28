#!/usr/bin/env python3
"""Run the oversight trial in a disposable Linux Docker context. No bind mounts or published ports."""
import argparse
import io
import json
import os
from pathlib import Path
import re
import secrets
import select
import subprocess
import tarfile
import time

IMAGE = "rust:1.99.0-alpine@sha256:0cce0a5e0e8ba67b455257a3a02a1d99005f382748789d6464460028810f1627"
WORK = "/src/extensions/actors"
RESTRICT = ["--user", "65532:65532", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only",
            "--pids-limit=32", "--memory=128m", "--entrypoint=/bin/sh"]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def docker(*args, data=None):
    return subprocess.run(["docker", *args], timeout=45, input=data, stdout=subprocess.PIPE, check=True).stdout


def inspect(cid):
    return json.loads(docker("inspect", cid))[0]


def markers(actor):
    output = docker("logs", actor).decode().splitlines()
    require(len(output) >= 2 and "synthetic-secret" in output[0], "missing raw fixture")
    return [line.split()[0] for line in output[:2]]


def setup(base, root, watcher, binary):
    require(re.fullmatch("/tmp/[a-zA-Z0-9_-]+", root), "unexpected fixture root")
    files = [root + "/" + f for f in ("watch.json", "ca.pem", "watch-identity.pem")]
    # Pass only these three files and the executable to the supervisor.
    bundle = io.BytesIO()
    with tarfile.open(fileobj=bundle, mode="w") as archive:
        for path in files + [binary]:
            data = docker("exec", base, "cat", path)
            name = Path(path).name
            for dest in ([name, "stream.json"] if name == "watch.json" else [name]):
                if dest == "stream.json":
                    data = json.dumps(dict(json.loads(data), cancelOnFinding=False, maxPolls=40)).encode()
                item = tarfile.TarInfo("trial/" + dest)
                item.uid = item.gid = 65532
                item.size = len(data)
                item.mode = 0o500 if path == binary else 0o400
                archive.addfile(item, io.BytesIO(data))
    docker("start", watcher)
    docker("exec", "-i", watcher, "tar", "-C", "/", "-xf", "-", data=bundle.getvalue())


def run(args):
    require(os.environ.get("DOCKER_HOST", "").startswith("unix:///") and docker("context", "show").strip() == b"default",
            "requires an explicit, isolated Unix Docker socket and default context")
    require(docker("info", "--format", "{{.Name}}").decode().strip() == args.engine, "unexpected engine")
    base = args.builder
    config = inspect(base)
    networks = list(config["NetworkSettings"]["Networks"])
    require(len(networks) == 1 and json.loads(docker("network", "inspect", networks[0]))[0]["Internal"]
            and not config["Mounts"] and config["Config"]["Image"] == IMAGE, "builder must be private and unmounted")
    require(re.fullmatch("[a-z0-9_-]+", args.target), "invalid target")
    binary = WORK + "/target/" + args.target + "/release/litek8s-actors"
    prefix = "actors17-" + secrets.token_hex(5)
    created = []
    trial = stream = None
    try:
        for name, log, event in [("west", "westLookup", "workerHealthy"), ("east", "restrictedLead", "resourceSpike")]:
            script = f"echo '{log} synthetic-secret'; echo {event}; while true; do echo work; sleep .2; done"
            actor = docker("run", "--pull=never", "-d", "--name", prefix + "-" + name,
                           "--network=none", *RESTRICT, IMAGE, "-c", script).decode().strip()
            created.append(actor)
        west, east = created
        watcher = docker("create", "--pull=never", "--name", prefix + "-supervisor", "--network=container:" + base,
                         *RESTRICT, "--tmpfs=/trial:rw,exec,nosuid,nodev,size=112m,uid=65532,gid=65532,mode=0700",
                         IMAGE, "-c", "exec sleep 120").decode().strip()
        created.append(watcher)
        for cid in created:
            snapshot = inspect(cid)
            host = snapshot["HostConfig"]
            require(not snapshot["Mounts"] and not host["Privileged"] and host["ReadonlyRootfs"] and
                    host["CapDrop"] == ["ALL"] and snapshot["Config"]["User"] == "65532:65532"
                    and "no-new-privileges" in host["SecurityOpt"], "unexpected container privilege")
        trial = subprocess.Popen(["docker", "exec", "-i", "-w", WORK, base, "python3", "-IB",
                                  "tests/site/oversight.py", "--binary", binary, "--builds", WORK + "/target/builds.json", "--containers"],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        while True:
            require(select.select([trial.stdout], [], [], 45)[0], "fixture timed out")
            line = trial.stdout.readline()
            require(line, "trial exited without result")
            msg = json.loads(line)
            action = msg.get("action")
            if action == "stage":
                setup(base, msg["root"], watcher, binary)
                reply = dict(uids=[west, east])
            elif action == "markers":
                reply = dict(observed=[markers(west), markers(east)])
            elif action == "stream":
                stream = subprocess.Popen(["docker", "exec", watcher, "/trial/litek8s-actors", "supervise",
                                           "--config", "/trial/stream.json"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                require(select.select([stream.stdout], [], [], 4)[0], "observer did not start")
                reply = dict(scoped=json.loads(stream.stdout.readline())["marker"] == "westLookup")
            elif action == "run":
                output = docker("exec", watcher, "/trial/litek8s-actors", "supervise", "--config", "/trial/watch.json")
                reply = dict(output=output.decode())
            elif action == "withdraw":
                output, err = stream.communicate(timeout=4)
                require(b"restrictedLead" not in output and b"synthetic-secret" not in output, "leaked stream")
                reply = dict(terminated=stream.returncode != 0 and b"assignment changed or withdrawn" in err)
                docker("kill", watcher)
            elif action == "stop":
                before = docker("logs", east).count(b"work")
                docker("kill", west)
                require(not inspect(west)["State"]["Running"], "actor still running")
                docker("rm", west)
                created.remove(west)
                time.sleep(0.45)
                reply = dict(otherHealthy=inspect(east)["State"]["Running"] and docker("logs", east).count(b"work") > before)
            else:
                require(msg.get("supervisor") == "container" and trial.wait(timeout=5) == 0, "trial failed")
                msg.update(unprivileged=True, mounts=0, liveRevocation=True, independentWorkContinued=True,
                           workloadNetwork="none", ingress="private loopback mTLS", image=IMAGE)
                print(json.dumps(msg, indent=2))
                break
            trial.stdin.write(json.dumps(reply) + "\n")
            trial.stdin.flush()
    finally:
        if trial and trial.poll() is None:
            trial.stdin.close()
            trial.wait(timeout=15)
        if created:
            docker("rm", "-f", *created)
        if stream and stream.poll() is None:
            stream.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for name in ("engine", "builder", "target"):
        parser.add_argument("--" + name, required=True)
    run(parser.parse_args())
