#!/usr/bin/env python3
"""Exercise signed trusted Jobs with the preseeded ARM64 BusyBox fixture.
Run as root inside a new disposable small-host guest. Destroy it after use.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time

IMAGE = "docker.io/library/busybox@sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05"
CACHE = "22b4eae1be55907aa238863921e0294aef130c79014901c3f95dd8d358eabe37"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def digest(path):
    return "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()


def run(root, pair, cache):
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
    with (root / "server.log").open("wb") as log:
        proc = subprocess.Popen([binary, "apiserver", "--listen", "127.0.0.1:6443", "--runtime", "crun",
                                 "--data-dir", root / "data", "--node-dir", root / "node",
                                 "--kubeconfig", root / "admin"], env=env, stdout=log, stderr=log)

    def agent(*args):
        return json.loads(output(binary, "agent-run", "-n", "trial", *args))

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
        run = agent("start", "--profile", "trusted-oci", "--seconds", "120")
        require(run["phase"] == "waiting_for_approval" and run["job"]["host_revision"] == "fixture", "expected hold")
        ids = run["run_id"], run["attempt_id"]
        denied = subprocess.run([binary, "agent-run", "-n", "trial", "step", *ids], env=env,
                                cwd=root, timeout=30, capture_output=True)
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
        print("PASS signed host, denied missing grant, signed image, trusted Job, export and cleanup")
    finally:
        proc.terminate()
        proc.wait(timeout=30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    parser.add_argument("pair", type=Path)
    parser.add_argument("cache", type=Path)
    args = parser.parse_args()
    require(os.geteuid() == 0 and os.uname().sysname == "Linux" and os.uname().machine == "aarch64", "need a Linux ARM64 small-host guest")
    require(not os.getenv("KUBECONFIG") and not os.getenv("DOCKER_HOST"), "unset client environment")
    require(not Path("/sys/fs/cgroup/litek8s").exists() and not Path("/run/litek8s").exists(), "need a fresh guest")
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 6443))
    directory = Path(tempfile.mkdtemp(prefix="agent-test-", dir="/tmp"))
    print(directory, flush=True)
    run(directory, args.pair.resolve(), args.cache.resolve())
