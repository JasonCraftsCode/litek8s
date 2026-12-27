#!/usr/bin/env python3
"""Exercise signed trusted Jobs with the preseeded ARM64 BusyBox fixture.
Run as root inside a new disposable small-host guest. Destroy it after use.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import resource
import runpy
import shutil
import socket
import subprocess
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
import time

IMAGE = "docker.io/library/busybox@sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05"
CACHE = "22b4eae1be55907aa238863921e0294aef130c79014901c3f95dd8d358eabe37"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def digest(path):
    return "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()


def measure(pid, done, readings, interval=.01):
    process = runpy.run_path(str(Path(__file__).with_name("resource-sample.py")))["process"]
    cgroup = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs")
    while not done.is_set():
        row = {"monotonic_ns": time.monotonic_ns(), "server": process(pid), "monitors": []}
        if cgroup.is_file():
            for monitor in cgroup.read_text().split():
                try:
                    cmd = Path("/proc", monitor, "cmdline").read_bytes().split(b"\0")
                    if cmd[1:2] == [b"crun-shim"]:
                        row["monitors"].append(process(int(monitor)))
                except (ProcessLookupError, FileNotFoundError):
                    pass
        readings.append(row)
        done.wait(interval)


def run(root, pair, cache, evidence=None, restricted=False):
    release = root / "release"
    (release / "bin").mkdir(parents=True)
    files = {}
    for name in ("litek8s", "litek8s-shim"):
        target = release / "bin" / name
        shutil.copy2(pair / name, target)
        files["bin/" + name] = digest(target)
    binary = release / "bin/litek8s"
    images = root / "node/crun/images"
    images.mkdir(parents=True)
    require(digest(cache) == "sha256:" + CACHE, "unexpected BusyBox cache")
    subprocess.run(["tar", "-xzf", cache, "-C", images], check=True)
    env = dict(PATH=os.environ["PATH"], HOME=str(root), LITEK8S_HOME=str(root / "home"),
               LITEK8S_HOST_TRUST=str(root / "host.root"), LITEK8S_IMAGE_TRUST=str(root / "image.root"),
               KUBECONFIG=str(root / "admin"), DOCKER_HOST="unix://" + str(root / "absent.sock"))

    def output(*args):
        return subprocess.check_output(args, env=env, cwd=root, timeout=30)

    output("openssl", "genpkey", "-algorithm", "Ed25519", "-out", "key")
    signer = output("openssl", "pkey", "-in", "key", "-pubout", "-outform", "DER")[-32:].hex()
    expires = int(time.time()) + 600

    def sign(name, **fields):
        policy = root / (name + ".json")
        policy.write_text(json.dumps(dict(signer=signer, expires=expires, revision="fixture", **fields)))
        output("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "key", "-in", policy, "-out", name + ".sig")
        (root / (name + ".root")).write_text(json.dumps(dict(policy=policy.name, keys=[signer], pin=digest(policy))))

    # Ephemeral test root only. The test signs exactly the supplied pair.
    output("tar", "-cf", "pair.tar", "-C", release, "bin")
    sign("host", host=dict(platform="linux-aarch64", version=output(binary, "--version").decode().split()[1],
                           bundle=digest(root / "pair.tar"), files=files, provenance="fixture", sbom="fixture"))
    sign("image", grants=[])
    extra = []
    if restricted:
        policy = root / "egress.json"
        policy.touch(mode=0o600)
        # Projection is permitted. No upstream is authorized by this fixture.
        policy.write_text(json.dumps({"listen": "10.42.0.1:8443", "routes": {}}))
        env["LITEK8S_EGRESS_CONFIG"] = str(policy)
        extra = ["--authorization-mode", "RBAC", "--tls-san", "10.42.0.1"]
    with (root / "server.log").open("wb") as log:
        proc = subprocess.Popen([binary, "apiserver", "--listen", "127.0.0.1:6443", "--runtime", "crun",
                                 "--data-dir", root / "data", "--node-dir", root / "node",
                                 "--kubeconfig", root / "admin", *extra], env=env, stdout=log, stderr=log)

    readings, clients = [], []
    done = threading.Event()
    if evidence:
        pool = ThreadPoolExecutor(max_workers=1)
        sampling = pool.submit(measure, proc.pid, done, readings)

    def agent(*args, denied=False):
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        result = subprocess.run([binary, "agent-run", "-n", "trial", *args], env=env,
                                cwd=root, timeout=30, capture_output=True, check=not denied)
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        clients.append({"command": args[0], "denied": denied, "cpu_seconds":
                        (after.ru_utime + after.ru_stime) - (before.ru_utime + before.ru_stime)})
        return result if denied else json.loads(result.stdout)

    try:
        for _ in range(60):
            require(proc.poll() is None, "server failed")
            if (root / "admin").is_file():
                break
            time.sleep(.5)
        require((root / "admin").is_file(), "no fixture kubeconfig")
        output("kubectl", "wait", "--for=condition=Ready", "nodes", "--all", "--timeout=25s")
        output("kubectl", "create", "ns", "trial")
        output("kubectl", "annotate", "ns", "trial", "litek8s.dev/trusted-agent-image=" + IMAGE)
        if restricted:
            output("kubectl", "annotate", "ns", "trial", "litek8s.dev/trusted-agent-route=inventory")
        run = agent("start", "--profile", "trusted-oci", "--seconds", "120")
        require(run["phase"] == "waiting_for_approval" and run["job"]["host_revision"] == "fixture", "expected hold")
        ids = run["run_id"], run["attempt_id"]
        template = json.loads(output("kubectl", "-n", "trial", "get", "job", "agent-" + ids[1], "-o", "json"))
        pod = template["spec"]["template"]
        require(pod["metadata"].get("annotations", {}).get("litek8s.dev/egress-route") ==
                ("inventory" if restricted else None), "unexpected route")
        tokens = [source["serviceAccountToken"] for volume in pod["spec"]["volumes"]
                  for source in volume.get("projected", {}).get("sources", []) if "serviceAccountToken" in source]
        require(tokens == ([{"audience": "litek8s.dev/egress", "expirationSeconds": 600, "path": "token"}]
                           if restricted else []), "unexpected projection")
        denied = agent("step", *ids, denied=True)
        require(denied.returncode != 0 and b"no current image grant" in denied.stderr, "expected missing grant")
        require(agent("status", ids[0])["phase"] == "waiting_for_approval", "unapproved Job released")
        owner = run["owner"]
        repo, manifest = IMAGE.split("@")
        sign("image", grants=[dict(cluster=owner["cluster_uid"], namespace_uid=owner["namespace_uid"],
                                   service_account_uid=run["job"]["account_uid"], repository=repo, digest=manifest,
                                   revision="fixture", expires=expires)])
        for _ in range(90):
            run = agent("step", *ids)
            if not run["cleanup_pending"]:
                break
            time.sleep(.5)
        require(run["phase"] == "succeeded" and not run["cleanup_pending"], "Job or cleanup failed: " + run["phase"])
        result = agent("export", ids[0])
        require(result["succeeded"] == 1 and result["image"] == IMAGE, "invalid export")
        objects = json.loads(output("kubectl", "-n", "trial", "get", "pods,jobs,sa", "-o", "json"))
        require(all(obj["metadata"]["name"] == "default" for obj in objects["items"]), "cleanup incomplete")
    finally:
        if evidence:
            done.set()
            pool.shutdown(wait=True)
        proc.terminate()
        proc.wait(timeout=30)
    if evidence:
        sampling.result()
        require(len(readings) > 1 and any(row["monitors"] for row in readings), "no monitor sampled")
        require(len({row["server"]["start_ticks"] for row in readings}) == 1, "server restarted")
        with evidence.open("x") as f:
            json.dump({"restricted": restricted, "clock_ticks_per_second": os.sysconf("SC_CLK_TCK"), "pair": files,
                       "clients": clients, "samples": readings}, f)
    print("PASS signed host, denied missing grant, signed image, trusted Job, export and cleanup")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    parser.add_argument("pair", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--restricted", action="store_true", help="require the guarded route and token projection")
    parser.add_argument("--evidence", type=Path, help="record litek8s server, monitor and agent-run client usage")
    args = parser.parse_args()
    require(os.geteuid() == 0 and os.uname().sysname == "Linux" and os.uname().machine == "aarch64", "need a Linux ARM64 small-host guest")
    require(not os.getenv("KUBECONFIG") and not os.getenv("DOCKER_HOST"), "unset client environment")
    require(not Path("/sys/fs/cgroup/litek8s").exists() and not Path("/run/litek8s").exists(), "need a fresh guest")
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 6443))
    directory = Path(tempfile.mkdtemp(prefix="agent-test-", dir="/tmp"))
    print(directory, flush=True)
    run(directory, args.pair.resolve(), args.cache.resolve(), args.evidence, args.restricted)
