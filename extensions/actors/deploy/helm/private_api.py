"""Ephemeral localhost API for a pinned Helm v4 binary.

Never forward a Helm HTTP request. This process has only a snapshot of one
release. A separate trusted executor verifies the final plan before issuing
any cluster requests. No chart hooks, plugins, watchers or repositories.
"""
import base64
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import threading
from urllib.parse import urlsplit


def require(test, message="release boundary violation"):
    if not test:
        raise ValueError(message)


def pairs(items):
    result = dict(items)
    require(len(items) == len(result), "duplicate key")
    return result


def decode(raw):
    return json.loads(raw, object_pairs_hook=pairs)


def load(path):
    return decode(Path(path).read_bytes())


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def label(s):
    return isinstance(s, str) and re.fullmatch("[a-z0-9](?:[a-z0-9-]{0,51}[a-z0-9])?", s)


def fields(raw):
    """Bounded length-delimited subset used by Helm's typed Secret client."""
    pos = 0

    def varint():
        nonlocal pos
        value = 0
        for shift in range(0, 64, 7):
            byte = raw[pos]
            pos += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value
        raise ValueError("oversized varint")

    result = {}
    while pos < len(raw):
        tag = varint()
        wire, key = tag & 7, tag >> 3
        require(wire in (0, 2) and key > 0)
        value = varint()
        if wire == 2:
            end = pos + value
            require(end <= len(raw))
            value, pos = raw[pos:end], end
        result.setdefault(key, []).append(value)
    return result


def one(record, key, default=b""):
    (value,) = record.get(key, [default])
    return value


def mapping(record, key, binary=False):
    result = {}
    for raw in record.get(key, []):
        entry = fields(raw)
        name, value = one(entry, 1).decode(), one(entry, 2)
        require(name and name not in result)
        result[name] = base64.b64encode(value).decode() if binary else value.decode()
    return result


def storage_object(raw):
    require(raw[:4] == b"k8s\x00")
    envelope = fields(raw[4:])
    header = fields(one(envelope, 1))
    kind = one(header, 2).decode()
    if kind == "DeleteOptions":
        return {}
    require(kind == "Secret" and one(header, 1) == b"v1")
    obj = fields(one(envelope, 2))
    require(set(obj) == {1, 2, 3})
    meta = fields(one(obj, 1))
    require(set(meta) <= {1, 2, 3, 4, 5, 6, 7, 8, 11, 12} and not meta.get(12))
    return {"apiVersion": "v1", "kind": kind, "metadata": {
        "name": one(meta, 1).decode(), "namespace": one(meta, 3).decode(),
        "labels": mapping(meta, 11)}, "type": one(obj, 3).decode(), "data": mapping(obj, 2, True)}


def discover(path):
    if path == "/version":
        return {"major": "1", "minor": "34", "gitVersion": "v1.34.0"}
    if path == "/api":
        return {"kind": "APIVersions", "apiVersion": "v1", "versions": ["v1"], "serverAddressByClientCIDRs": []}
    if path == "/apis":
        return {"kind": "APIGroupList", "apiVersion": "v1", "groups": []}
    if path == "/api/v1":
        return {"apiVersion": "v1", "kind": "APIResourceList", "groupVersion": "v1",
                "resources": [{"name": plural, "singularName": kind.lower(), "namespaced": True, "kind": kind,
                               "verbs": ["create", "delete", "get", "list", "patch", "update"]}
                              for plural, kind in (("configmaps", "ConfigMap"), ("secrets", "Secret"))]}
    return None


class Snapshot:
    def __init__(self, namespace, release, records):
        require(label(namespace) and label(release))
        self.ns = namespace
        self.name = release
        self.objects = copy.deepcopy(records)
        self.changes = []
        self.denied = False
        self.prefix = "/api/v1/namespaces/" + namespace + "/"
        self.record = "sh.helm.release.v1." + release + ".v"

    def api(self, method, path, body):
        result = discover(path)
        if method == "GET" and result:
            return 200, result
        require(path.startswith(self.prefix))
        kind, _, name = path[len(self.prefix):].partition("/")
        require(kind in ("configmaps", "secrets"))
        if kind == "secrets" and not name and method == "GET":
            return 200, {"kind": "SecretList", "apiVersion": "v1", "metadata": {},
                         "items": [v for k, v in self.objects.items() if k.startswith(self.record)]}
        if method == "POST":
            require(not name)
            name = body["metadata"]["name"]
        if kind == "secrets":
            require(name.startswith(self.record) and name[len(self.record):].isdigit())
        else:
            require(name == self.name + "-setting")
        old = self.objects.get(name)
        if method == "GET":
            return (200, old) if old else (404, {"apiVersion": "v1", "kind": "Status", "status": "Failure",
                                            "message": "missing", "reason": "NotFound", "code": 404})
        require(method in ("POST", "PUT", "PATCH", "DELETE") and (method == "POST") == (old is None))
        if method == "DELETE":
            del self.objects[name]
            self.changes.append((method, old, None))
            return 200, {"apiVersion": "v1", "kind": "Status", "status": "Success", "code": 200}
        if method == "PATCH":
            require(kind == "configmaps" and set(body) == {"data"} and set(body["data"]) == {"value"})
            new = copy.deepcopy(old)
            new["data"] = body["data"]
        else:
            new = body
        require(new["metadata"]["name"] == name and new["metadata"].get("namespace", self.ns) in ("", self.ns))
        new["metadata"].update(namespace=self.ns,
                               uid=old["metadata"]["uid"] if old else secrets.token_hex(16),
                               resourceVersion=str(int(old["metadata"]["resourceVersion"]) + 1) if old else "1")
        new.update(apiVersion="v1", kind="Secret" if kind == "secrets" else "ConfigMap")
        self.objects[name] = new
        self.changes.append((method, old, new))
        return (201 if method == "POST" else 200), new


def run(binary, snapshot, args, timeout=10):
    # Helm never gets the operator's credentials. The private, unguessable
    # path also prevents a different local client from joining this run.
    cap = "/" + secrets.token_hex(32)
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def dispatch(self):
            path = urlsplit(self.path).path
            if not path.startswith(cap + "/"):
                self.send_error(403)
                return
            with lock:
                try:
                    length = int(self.headers.get("content-length", "0"))
                    require(0 <= length <= 2_097_152)
                    data = self.rfile.read(length)
                    if self.headers.get("content-type") == "application/vnd.kubernetes.protobuf":
                        body = storage_object(data)
                    else:
                        body = decode(data) if data else None
                    status, result = snapshot.api(self.command, path[len(cap):], body)
                except Exception:
                    snapshot.denied = True
                    status, result = 403, {"kind": "Status", "apiVersion": "v1", "status": "Failure",
                                           "reason": "Forbidden", "code": 403, "message": "scope denied"}
            encoded = json.dumps(result).encode()
            self.send_response(status)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = dispatch

    with tempfile.TemporaryDirectory() as folder, ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        worker.start()
        try:
            root = Path(folder)
            url = f"http://127.0.0.1:{server.server_port}{cap}"
            config = {"apiVersion": "v1", "kind": "Config", "current-context": "trial",
                      "clusters": [{"name": "private", "cluster": {"server": url}}],
                      "users": [{"name": "isolated", "user": {}}],
                      "contexts": [{"name": "trial", "context": {"cluster": "private", "user": "isolated"}}]}
            path = root / "kubeconfig"
            path.write_text(json.dumps(config))
            path.chmod(0o600)
            env = {"HOME": folder, "KUBECONFIG": str(path), "HELM_DRIVER": "secret",
                   "HELM_PLUGINS": str(root / "empty"), "HELM_NO_PLUGINS": "1"}
            proc = subprocess.run([binary, *args, "--namespace", snapshot.ns], env=env, cwd=folder,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  timeout=timeout)
            require(proc.returncode == 0 and not snapshot.denied, "Helm refused the private release plan")
            return proc.stdout
        finally:
            server.shutdown()
            worker.join()
