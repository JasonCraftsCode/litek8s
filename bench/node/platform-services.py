#!/usr/bin/env python3
"""Loopback-only service dependencies in a disposable Linux guest.

Copy bundle.py from examples/platform/tools and resource-sample.py alongside
this file. All endpoints, keys, images and storage are private to the trial.
"""

import argparse
import base64
import hashlib
import http.client
import io
import json
import os
import runpy
import secrets
import socket
import subprocess
import tarfile
import tempfile
import time
import urllib.parse
from contextlib import closing, contextmanager
from pathlib import Path

from bundle import CONFIG, MANIFEST, stage

ARCH = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "amd64"}[os.uname().machine]
TOOLS = {
    "bao": "5c89a3f9548bcde54f33f2c55b7eb378814d100c63a7ce8f332ba9330f9ec04a",
    "registry": "a092ba5c339ca67b1f4559bea355c27c63a76c6883042ed04bc81c49dc5af62d",
    "kubectl": "316d712726d857c20744c57cb36aa47cfc79bc0af7e82cebf3780244b654c073",
} if ARCH == "amd64" else {
    "bao": "30f2fd577fdb9e90962761a2722e33d26f044963e16aaad790c2c63275412888",
    "registry": "ef060e825381a9e5946216af65e77fbb39cde21928add8179e89c988fe32cd86",
    "kubectl": "9fe8aadd5aab9421978c7ac95de6fad304a3c4c0ce9dbf4127579779e0699080",
}
HOST = "127.0.0.1"
REPO = "/v2/trial/web"
HERE = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def port():
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        return sock.getsockname()[1]


@contextmanager
def service(root, name, address, *args):
    with (root / f"{name}.log").open("ab") as log:
        proc = subprocess.Popen(args, stdout=log, stderr=log, cwd=root)
    try:
        for _ in range(150):
            require(proc.poll() is None, f"{name} exited before listening")
            try:
                socket.create_connection((HOST, address), timeout=0.5).close()
                break
            except OSError:
                time.sleep(0.1)
        else:
            raise RuntimeError(f"{name} startup timed out")
        yield proc.pid
        require(proc.poll() is None, f"{name} stopped unexpectedly")
    finally:
        proc.terminate()
        proc.wait(timeout=20)


def request(address, method, path, expected, body=None, headers=None):
    if isinstance(address, Registry):
        headers = {**(headers or {}), "Authorization": address.authorization}
        address = address.port
    with closing(http.client.HTTPConnection(HOST, address, timeout=10)) as conn:
        conn.request(method, path, body, headers or {})
        reply = conn.getresponse()
        data = reply.read(4 * 1024 * 1024 + 1)
        require(len(data) <= 4 * 1024 * 1024, "oversized response")
        require(reply.status in expected, f"{method} {path.partition('?')[0]} returned {reply.status}")
        return data, reply.headers


def oci(root, version, files=()):
    # The cold-pull trial also adds a runnable subset of the pinned guest image.
    blobs = root / "blobs/sha256"
    blobs.mkdir(parents=True)

    def add(data, kind):
        if not isinstance(data, bytes):
            data = json.dumps(data, sort_keys=True).encode()
        digest = hashlib.sha256(data).hexdigest()
        (blobs / digest).write_bytes(data)
        return {"mediaType": kind, "digest": "sha256:" + digest, "size": len(data)}

    stream = io.BytesIO()
    with tarfile.open(mode="w", fileobj=stream) as tar:
        info = tarfile.TarInfo("version")
        info.size = len(version)
        tar.addfile(info, io.BytesIO(version))
        for path, name in files:
            tar.add(path, arcname=name, recursive=False)
    layer = add(stream.getvalue(), "application/vnd.oci.image.layer.v1.tar")
    config = add(
        {
            "os": "linux",
            "architecture": ARCH,
            "config": {},
            "rootfs": {"type": "layers", "diff_ids": [layer["digest"]]},
        },
        CONFIG,
    )
    desc = add({"schemaVersion": 2, "mediaType": MANIFEST, "config": config, "layers": [layer]}, MANIFEST)
    (root / "oci-layout").write_text('{"imageLayoutVersion":"1.0.0"}')
    (root / "index.json").write_text(json.dumps({"schemaVersion": 2, "manifests": [desc]}))
    return desc["digest"]


class Registry:
    def __init__(self, port, password):
        self.port = port
        self.authorization = "Basic " + base64.b64encode(("trial:" + password).encode()).decode()


def upload(address, data, pin):
    _, start = request(address, "POST", REPO + "/blobs/uploads/", (202,), b"")
    url = urllib.parse.urlsplit(start["Location"])
    require(
        url.netloc == f"{HOST}:{address.port}" and url.path.startswith(REPO + "/blobs/uploads/"),
        "registry redirected upload outside this fixture",
    )
    path = url.path + "?" + url.query + "&digest=" + pin
    _, reply = request(address, "PUT", path, (201,), data, {"Content-Type": "application/octet-stream"})
    require(reply["Docker-Content-Digest"] == pin, "registry blob identity changed")


def transfer(root, source, target, pin):
    path = REPO + "/manifests/" + pin
    accept = {"Accept": MANIFEST}
    raw, headers = request(source, "GET", path, (200,), headers=accept)
    require(headers["Docker-Content-Digest"] == pin, "source manifest identity changed")
    manifest = json.loads(raw)
    blobs = root / "source/blobs/sha256"
    blobs.mkdir(parents=True)
    (blobs / pin[7:]).write_bytes(raw)
    for desc in [manifest["config"], *manifest["layers"]]:
        digest = desc["digest"]
        require(
            digest.startswith("sha256:") and len(digest) == 71 and all(c in "0123456789abcdef" for c in digest[7:]),
            "invalid blob digest",
        )
        data, _ = request(source, "GET", REPO + "/blobs/" + digest, (200,))
        (blobs / digest[7:]).write_bytes(data)
    source_dir = root / "source"
    (source_dir / "oci-layout").write_text('{"imageLayoutVersion":"1.0.0"}')
    index = {"schemaVersion": 2, "manifests": [{"digest": pin, "size": len(raw), "mediaType": MANIFEST}]}
    (source_dir / "index.json").write_text(json.dumps(index))
    stage(source_dir, root / "verified", ARCH, [pin])
    publish(root / "verified", target, pin)


def publish(root, target, pin):
    blobs = root / "blobs/sha256"
    for path in blobs.iterdir():
        if path.name != pin[7:]:
            upload(target, path.read_bytes(), "sha256:" + path.name)
    path = REPO + "/manifests/" + pin
    raw = (blobs / pin[7:]).read_bytes()
    _, reply = request(target, "PUT", path, (201,), raw, {"Content-Type": MANIFEST})
    require(reply["Docker-Content-Digest"] == pin, "registry manifest identity changed")
    require(request(target, "GET", path, (200,), headers={"Accept": MANIFEST})[0] == raw, "manifest changed")
    for blob in blobs.iterdir():
        if blob.name != pin[7:]:
            path = REPO + "/blobs/sha256:" + blob.name
            size = blob.stat().st_size
            limit = 4 * 1024 * 1024
            if size <= limit:
                data, _ = request(target, "GET", path, (200,))
                checksum = hashlib.sha256(data)
            else:
                # The amd64 cold-pull layer exceeds the per-response limit.
                checksum = hashlib.sha256()
                for start in range(0, size, limit):
                    end = min(start + limit, size) - 1
                    data, reply = request(target, "GET", path, (206,), headers={"Range": f"bytes={start}-{end}"})
                    require(reply["Content-Range"] == f"bytes {start}-{end}/{size}", "wrong blob range")
                    require(len(data) == end - start + 1, "incomplete blob range")
                    checksum.update(data)
            require(checksum.hexdigest() == blob.name, "destination blob changed")


@contextmanager
def registry(root, name):
    # The fixture guest supplies Python 3.12 and libxcrypt with bcrypt.
    import crypt

    address = port()
    password = secrets.token_hex(24)
    account = root / (name + ".htpasswd")
    encoded = crypt.crypt(password, crypt.mksalt(crypt.METHOD_BLOWFISH, rounds=1024))
    require(encoded and encoded.startswith("$2"), "bcrypt unavailable")
    account.write_text("trial:" + encoded + "\n")
    cfg = root / (name + ".yaml")
    cfg.write_text(
        json.dumps(
            {
                "version": "0.1",
                "storage": {"filesystem": {"rootdirectory": str(root / name)}},
                "auth": {"htpasswd": {"realm": "fixture", "path": str(account)}},
                "http": {"addr": f"{HOST}:{address}"},
                "log": {"level": "error"},
            }
        )
    )
    with service(root, name, address, HERE / "registry", "serve", cfg):
        request(address, "GET", "/v2/", (401,))
        request(Registry(address, "wrong"), "POST", REPO + "/blobs/uploads/", (401,), b"")
        client = Registry(address, password)
        request(client, "GET", "/v2/", (200,))
        yield client
    log = (root / (name + ".log")).read_text()
    require(password not in log and client.authorization not in log, "registry logged credentials")


def registries(root):
    v1, v2 = oci(root / "first", b"one"), oci(root / "second", b"two")
    with registry(root, "a") as a, registry(root, "b") as b:
        request(Registry(b.port, "wrong"), "GET", "/v2/", (401,))
        publish(root / "first", a, v1)
        request(b, "GET", REPO + "/manifests/" + v1, (404,))
        transfer(root / "forward", a, b, v1)
        publish(root / "second", b, v2)
        request(a, "GET", REPO + "/manifests/" + v2, (404,))
        transfer(root / "reverse", b, a, v2)
    with registry(root, "a") as a:
        for pin in (v1, v2):
            data, _ = request(a, "GET", REPO + "/manifests/" + pin, (200,), headers={"Accept": MANIFEST})
            require("sha256:" + hashlib.sha256(data).hexdigest() == pin, "lost manifest after restart")
    return [v1, v2]


def secrets_trial(root, binary):
    address = port()
    cfg = root / "bao.json"
    peer = port()
    cfg.write_text(
        json.dumps(
            {
                "storage": {"raft": {"path": str(root / "store"), "node_id": "trial"}},
                "cluster_addr": f"https://{HOST}:{peer}",
                "api_addr": f"http://{HOST}:{address}",
                "listener": {
                    "tcp": {
                        "address": f"{HOST}:{address}",
                        "cluster_address": f"{HOST}:{peer}",
                        "tls_disable": True,
                    }
                },
            }
        )
    )

    def api(path, body=None, token=None, expect=(200, 204)):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["X-Vault-Token"] = token
        raw, _ = request(
            address,
            "GET" if body is None else "POST",
            "/v1/" + path,
            expect,
            json.dumps(body).encode() if body is not None else None,
            headers,
        )
        return json.loads(raw) if raw else None

    def store():
        return service(root, "bao", address, HERE / "bao", "server", "-config", cfg)

    def unseal(keys):
        require(api("sys/seal-status")["sealed"], "store was not sealed")
        require(api("sys/unseal", {"key": keys[0]})["sealed"], "one share opened the store")
        require(not api("sys/unseal", {"key": keys[1]})["sealed"], "two shares failed to open the store")
        # Unseal can return before the Raft node has elected an active writer.
        for _ in range(150):
            health = api("sys/health", expect=(200, 429, 503))
            if health["initialized"] and not health["sealed"] and not health["standby"]:
                return
            time.sleep(0.1)
        raise RuntimeError("OpenBao did not become active after unseal")

    (root / "store").mkdir()
    with store():
        init = api("sys/init", {"secret_shares": 3, "secret_threshold": 2})
        shares, admin = init["keys"], init["root_token"]
        unseal(shares)
        api("sys/mounts/kv", {"type": "kv", "options": {"version": "2"}}, admin)
        secret = "kv/data/demo/provider"
        initial, rotated = secrets.token_hex(24), secrets.token_hex(24)
        api(secret, {"data": {"key": initial}}, admin)
        api("sys/policies/acl/reader", {"policy": 'path "' + secret + '" { capabilities = ["read"] }'}, admin)
        api("sys/auth/kubernetes", {"type": "kubernetes"}, admin)
        snapshot = root / "raft.snap"

        def raft(action):
            subprocess.run(
                [HERE / "bao", "operator", "raft", "snapshot", action, snapshot],
                env={**os.environ, "BAO_ADDR": f"http://{HOST}:{address}", "BAO_TOKEN": admin},
                stdout=subprocess.DEVNULL,
                check=True,
                timeout=30,
            )

        raft("save")
        require(snapshot.stat().st_size > 0 and initial.encode() not in snapshot.read_bytes(), "invalid snapshot")
        api(secret, {"data": {"key": rotated}, "options": {"cas": 1}}, admin)
        require(api(secret, token=admin)["data"]["data"]["key"] == rotated, "write before restore failed")
        raft("restore")
        # A restore can respond before the Raft state machine has reloaded.
        for _ in range(150):
            if api("sys/seal-status")["sealed"]:
                unseal(shares)
            state = api(secret, token=admin, expect=(200, 503))
            if state and state.get("data", {}).get("data", {}).get("key") == initial:
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("snapshot restore did not recover the original value")

    # The service account reviewer holds only TokenReview permission.
    kube = root / "admin"
    endpoint = port()
    host = f"{HOST}:{endpoint}"
    sample = runpy.run_path(str(HERE / "resource-sample.py"))["process"]

    def k(*args):
        return subprocess.check_output(
            [HERE / "kubectl", "--kubeconfig", kube, "--cache-dir", root / "cache", "--request-timeout=5s", *args],
            stderr=subprocess.DEVNULL,
            cwd=root,
            timeout=12,
            text=True,
        ).strip()

    def login(token, expect=(200,)):
        return api("auth/kubernetes/login", {"role": "reader", "jwt": token}, expect=expect)

    def read(token):
        return api(secret, token=token)["data"]["data"]["key"]

    with (
        store(),
        service(
            root,
            "litek8s",
            endpoint,
            binary,
            "apiserver",
            "--listen",
            host,
            "--node-name",
            "services",
            "--node-ip",
            HOST,
            "--advertise-address",
            host,
            "--no-wireguard",
            "--no-cluster-dns",
            "--in-cluster-port",
            "0",
            "--no-node",
            "--authorization-mode=RBAC",
            "--data-dir",
            root / "cluster",
            "--kubeconfig",
            kube,
        ) as pid,
    ):
        unseal(shares)
        for _ in range(100):
            try:
                if kube.is_file() and k("get", "--raw=/readyz") == "ok":
                    break
            except subprocess.CalledProcessError:
                pass
            time.sleep(0.1)
        else:
            raise RuntimeError("litek8s failed to become ready")
        require(k("config", "current-context") == "litek8s", "unexpected cluster context")
        cluster = json.loads(k("config", "view", "--minify", "--raw", "-o", "json"))["clusters"][0]["cluster"]
        require(cluster["server"] == "https://" + host, "unexpected cluster address")
        ca = base64.b64decode(cluster["certificate-authority-data"]).decode()
        before = sample(pid)
        k("create", "namespace", "demo")
        k("create", "namespace", "other")
        for ns in ("demo", "other"):
            k("-n", ns, "create", "sa", "reader")
        k("-n", "demo", "create", "sa", "reviewer")
        k("create", "clusterrole", "reviewer", "--verb=create", "--resource=tokenreviews.authentication.k8s.io")
        k("create", "clusterrolebinding", "reviewer", "--clusterrole=reviewer", "--serviceaccount=demo:reviewer")
        reviewer = k("-n", "demo", "create", "token", "reviewer", "--duration=10m")
        api(
            "auth/kubernetes/config",
            {
                "kubernetes_host": cluster["server"],
                "kubernetes_ca_cert": ca,
                "token_reviewer_jwt": reviewer,
                "disable_local_ca_jwt": True,
            },
            admin,
        )
        api(
            "auth/kubernetes/role/reader",
            {
                "bound_service_account_names": ["reader"],
                "bound_service_account_namespaces": ["demo"],
                "audience": "service-trial",
                "token_policies": ["reader"],
                "token_ttl": "2m",
            },
            admin,
        )
        token = k("-n", "demo", "create", "token", "reader", "--audience=service-trial", "--duration=10m")
        login(k("-n", "other", "create", "token", "reader", "--audience=service-trial"), (403,))
        session = login(token)["auth"]["client_token"]
        require(read(session) == initial, "initial secret read failed after restart")
        api("kv/data/other/provider", token=session, expect=(403,))
        api(secret, {"data": {"key": rotated}}, session, (403,))
        api(secret, {"data": {"key": rotated}, "options": {"cas": 1}}, admin)
        require(read(session) == rotated, "rotation invisible to reader")
        api("auth/token/revoke", {"token": session}, admin)
        api(secret, token=session, expect=(403,))
        k("-n", "demo", "delete", "sa", "reader")
        login(token, (403,))
        after = sample(pid)
        require(before["start_ticks"] == after["start_ticks"], "server restarted")
    for log in root.glob("*.log"):
        require(
            not any(
                item in log.read_text() for item in [*shares, admin, initial, rotated, token, session, reviewer]
            ),
            "fixture logged sensitive data",
        )
    return {"before": before, "after": after, "clock_ticks_per_second": os.sysconf("SC_CLK_TCK")}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--disposable-vm", action="store_true", required=True)
    cli.add_argument("binary", type=Path)
    cli.add_argument("evidence", type=Path)
    args = cli.parse_args()
    require(os.getuid() != 0 and os.uname().sysname == "Linux", "use an unprivileged Linux guest account")
    for tool, sha in TOOLS.items():
        require(hashlib.sha256((HERE / tool).read_bytes()).hexdigest() == sha, "wrong tool digest for " + tool)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        os.environ.clear()
        os.environ.update(
            PATH="/usr/bin:/bin",
            HOME=temp,
            KUBECONFIG=str(root / "admin"),
            LITEK8S_HOME=str(root / "home"),
            DOCKER_HOST="unix:///unused",
        )
        result = {
            "services": TOOLS,
            "litek8s": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
            "manifests": registries(root),
            "server": secrets_trial(root, args.binary.resolve()),
            "registry_auth": "bcrypt",
            "snapshot_restore": True,
        }
    with args.evidence.open("x") as out:
        json.dump(result, out, indent=2)
    print("PASS Distribution 3.1.5 round trip and OpenBao 2.7.4 Kubernetes authentication, rotation and revocation")


if __name__ == "__main__":
    main()
