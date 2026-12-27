"""Run the adjacent release drill on loopback. Do not use host client configuration."""

import base64
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.request


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return str(sock.getsockname()[1])


def environment(root):
    return dict(PATH=os.environ["PATH"], HOME=str(root), KUBECONFIG=str(root / "admin"),
                LITEK8S_HOME=str(root), DOCKER_HOST="unix://" + str(root / "unused.sock"),
                RUST_MIN_STACK="8388608")


def admin_context(root):
    keys = {"certificate-authority-data", "client-certificate-data", "client-key-data"}
    for line in (root / "admin").read_text().splitlines():
        key, _, value = line.strip().partition(": ")
        if key in keys:
            (root / key).write_bytes(base64.b64decode(value, validate=True))
    ctx = ssl.create_default_context(cafile=str(root / "certificate-authority-data"))
    ctx.load_cert_chain(root / "client-certificate-data", root / "client-key-data")
    return ctx


@contextmanager
def serve(binary, root, init=False, leader=None, *, addresses=None):
    root.mkdir(exist_ok=True)
    (root / "admin").unlink(missing_ok=True)
    host = "127.0.0.1:" + (addresses[0] if addresses else port())
    url = "https://" + host
    args = [binary, "apiserver", "--listen", host, "--node-name", root.name,
            "--node-ip", "127.0.0.1", "--advertise-address", host, "--no-wireguard",
            "--no-cluster-dns", "--in-cluster-port", "0", "--no-node",
            "--data-dir", root / "data", "--kubeconfig", root / "admin"]
    env = environment(root)
    if init or leader or addresses:
        args.extend(["--raft-port", addresses[1] if addresses else port()])
    if init:
        args.append("--cluster-init")
    if leader:
        args.extend(["--server", leader[0]])
        env["LITEK8S_TOKEN"] = (leader[1] / "data/join-token").read_text().strip()
    # Older servers can log their enrollment credentials.
    with (root / "log").open("w") as log:
        proc = subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=log)
    try:
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                raise RuntimeError(f"{root.name} exited during startup")
            try:
                if (root / "admin").exists():
                    ctx = admin_context(root)
                    client = urllib.request.build_opener(
                        urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=ctx))
                    with client.open(url + "/readyz", timeout=2) as response:
                        response.read()
                    break
            except (OSError, ValueError):
                pass
            time.sleep(0.1)
        else:
            raise TimeoutError(f"{root.name} did not become ready")

        def secret(name="fixture", write=False):
            path = url + "/api/v1/namespaces/default/secrets"
            if write:
                data = {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": name},
                        "data": {"sequence": "NDI="}}
                request = urllib.request.Request(path, data=json.dumps(data).encode(),
                                                 headers={"Content-Type": "application/json"})
            else:
                request = path + "/" + name
            with client.open(request, timeout=10) as response:
                obj = json.load(response)
                return obj["metadata"]["uid"], obj["data"]["sequence"]

        yield url, root, secret
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise


def check(actual, expected):
    if actual != expected:
        raise RuntimeError("Secret UID or last write changed")


def drill(root, previous, new):
    old = previous / "litek8s"
    wal = root / "wal"
    with serve(old, wal) as (_, _, secret):
        expected = secret(write=True)
    shutil.copytree(wal / "data", root / "backup")
    with serve(new, wal) as (url, _, secret):
        check(secret(), expected)
        worker = root / "worker"
        worker.mkdir()
        env = environment(worker)
        env.update(FIXTURE_URL=url, LITEK8S_TOKEN=(wal / "data/agent-token").read_text().strip())
        subprocess.run([previous / "examples/legacy-worker"], check=True, env=env, timeout=20)
    # A preflight failure must leave the standalone rollback path usable.
    with socket.socket() as busy:
        busy.bind(("127.0.0.1", 0))
        busy.listen()
        failed = subprocess.run(
            [new, "apiserver", "--listen", "127.0.0.1:" + port(), "--cluster-init",
             "--node-name", "wal", "--node-ip", "127.0.0.1", "--no-wireguard",
             "--no-cluster-dns", "--no-node", "--in-cluster-port", "0",
             "--data-dir", wal / "data", "--raft-port", str(busy.getsockname()[1])],
            env=environment(wal), capture_output=True, timeout=15)
        if failed.returncode == 0 or b"failed to bind the raft listener" not in failed.stderr:
            raise RuntimeError("expected Raft listener preflight to fail")
    subprocess.run([new, "server", "compatibility", "--data-dir", wal / "data",
                    "--target", "0.2.28"], env=environment(wal), check=True)
    with serve(old, wal) as (_, _, secret):
        check(secret(), expected)
    restored = root / "restored"
    shutil.copytree(root / "backup", restored / "data")
    with serve(new, restored) as (_, _, secret):
        check(secret(), expected)
    print("WAL upgrade, rollback and separate restore passed")
    # Replace one voter on its original disks and addresses while the other
    # two retain quorum. A returning voter must also see writes it missed.
    addresses = port(), port()
    with serve(new, root / "leader", init=True) as leader, ExitStack() as stack:
        follower = stack.enter_context(serve(old, root / "follower", leader=leader, addresses=addresses))
        with serve(new, root / "third", leader=leader) as third:
            expected = leader[2]("mixed", write=True)
            check(follower[2]("mixed"), expected)
            check(third[2]("mixed"), expected)
            print("mixed control plane read-after-write passed")
            stack.close()
            missed = third[2]("during-upgrade", write=True)
            with serve(new, root / "follower", addresses=addresses) as upgraded:
                check(upgraded[2]("mixed"), expected)
                check(upgraded[2]("during-upgrade"), missed)
                final = upgraded[2]("after-upgrade", write=True)
                for other in (leader, third):
                    check(other[2]("after-upgrade"), final)
                print("in-place voter upgrade with quorum writes and catch-up passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        drill(Path(work), Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
