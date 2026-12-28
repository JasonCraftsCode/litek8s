"""Run the host CLI against private mTLS storage and the actual pinned Helm.

No ambient Kubernetes client, credential, chart, or release is accessed.
The fixture is deliberately not evidence of a cluster admission pass.
"""
import argparse
import base64
import copy
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/helm"))
import plan  # noqa: E402

require = plan.api.require
CM = "/api/v1/namespaces/apps/configmaps/west-setting"
SLOTS = "/api/v1/namespaces/apps/secrets/sh.helm.release.v1.west.v"
POLICY = "/apis/admissionregistration.k8s.io/v1/validatingadmissionpolicies/actor-helm.apps.west"


def b64(raw):
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def openssl(root, *args, data=None):
    return subprocess.run(["openssl", *args], cwd=root, input=data, capture_output=True,
                          check=True, timeout=10).stdout


def tls(root):
    require(ssl.HAS_TLSv1_3, "trial requires Python linked with TLS 1.3 support")
    (root / "ca.cnf").write_text("[req]\ndistinguished_name=dn\nx509_extensions=v3\n[dn]\n"
                                "[v3]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n")
    openssl(root, "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config", "ca.cnf",
            "-subj", "/CN=private", "-keyout", "ca.key", "-out", "ca.pem")
    for name, cn, usage in [("server", "localhost", "serverAuth"), ("client", "actor-helm.apps.west", "clientAuth")]:
        openssl(root, "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=" + cn,
                "-out", "req.csr", "-keyout", name + ".key")
        (root / "ext").write_text("basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
                                  "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n"
                                  "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=" + usage + "\n")
        openssl(root, "x509", "-req", "-in", "req.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
                "-CAcreateserial", "-days", "1", "-extfile", "ext", "-out", name + ".pem")
    (root / "client.pem").write_bytes((root / "client.pem").read_bytes() + (root / "client.key").read_bytes())
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(root / "server.pem", root / "server.key")
    ctx.load_verify_locations(cafile=root / "ca.pem")
    ctx.verify_mode = ssl.CERT_REQUIRED
    return ctx


def authority(root, role):
    openssl(root, "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", role + ".key")
    xy = openssl(root, "ec", "-in", role + ".key", "-pubout", "-outform", "DER")[-64:]
    keys = {"keys": [{"alg": "ES256", "kty": "EC", "crv": "P-256", "kid": role,
                      "x": b64(xy[:32]), "y": b64(xy[32:])}]}
    (root / (role + ".json")).write_text(json.dumps(keys))


def token(root, role, body, allow=True):
    now = int(time.time())
    auth = {"iat": now, "nbf": now, "exp": now + 120, "iss": "litek8s.dev/helm-" + role,
            "aud": ["litek8s.dev/actors/helm-adapter"], "decision": body, "allow": allow}
    unsigned = (b64(json.dumps({"alg": "ES256", "kid": role}).encode()) + "." +
                b64(json.dumps(auth).encode())).encode()
    sig = openssl(root, "dgst", "-sha256", "-sign", role + ".key", data=unsigned)
    n = sig[3]
    first = int.from_bytes(sig[4:4+n], "big")
    second = int.from_bytes(sig[6+n:], "big")
    signature = b64(first.to_bytes(32, "big") + second.to_bytes(32, "big"))
    (root / (role + ".jwt")).write_text(unsigned.decode() + "." + signature)


class Cluster:
    def __init__(self):
        self.objects = {}
        self.bad = []
        self.writes = []
        self.drop = False
        for name in ("kube-system", "jobs", "apps"):
            self.objects["/api/v1/namespaces/" + name] = {
                "metadata": {"name": name, "uid": name + "-uid"}, "status": {"phase": "Active"}}

    def populate(self, rendered):
        for i, item in enumerate(rendered["items"]):
            meta = item["metadata"]
            meta.update(uid="fixture-" + str(i), resourceVersion="1")
            if item["kind"] == "Secret":
                self.objects["/api/v1/namespaces/apps/secrets/" + meta["name"]] = item
            if item["kind"].startswith("ValidatingAdmissionPolicy"):
                path = POLICY if item["kind"] == "ValidatingAdmissionPolicy" else POLICY.replace("policies", "policybindings")
                self.objects[path] = item

    def install(self, binary, pin, name):
        result = plan.plan({"binary": binary, "sha256": pin, "release": name, "namespace": "apps",
                            "records": {}, "action": "install"})
        for key, value in result["records"].items():
            prefix = "secrets" if value["kind"] == "Secret" else "configmaps"
            self.objects["/api/v1/namespaces/apps/" + prefix + "/" + key] = value

    def handler(self):
        class Store(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def call(req):
                old = self.objects.get(req.path)
                permitted = req.path in (CM, POLICY, POLICY.replace("policies", "policybindings")) or (
                    req.path.startswith(SLOTS) and req.path[len(SLOTS):] in list("12345678")) or (
                    req.path in ["/api/v1/namespaces/" + n for n in ("apps", "jobs", "kube-system")])
                if not permitted:
                    self.bad.append(req.path)
                    req.send_error(403)
                    return
                if not old:
                    req.send_error(404)
                    return
                if req.command != "GET":
                    require(req.path == CM or req.path.startswith(SLOTS))
                    data = plan.api.decode(req.rfile.read(int(req.headers["content-length"])))
                    expected = data["metadata"] if req.command == "PUT" else data["preconditions"]
                    for key in ("uid", "resourceVersion"):
                        require(expected[key] == old["metadata"][key])
                    self.writes.append(req.path)
                    if req.command == "PUT":
                        data["metadata"]["resourceVersion"] = str(int(old["metadata"]["resourceVersion"]) + 1)
                        old = self.objects[req.path] = data
                    else:
                        del self.objects[req.path]
                    if self.drop:
                        self.drop = False
                        return
                raw = json.dumps(old).encode()
                req.send_response(200)
                req.send_header("Content-Type", "application/json")
                req.send_header("Content-Length", str(len(raw)))
                req.end_headers()
                req.wfile.write(raw)

            do_GET = do_PUT = do_DELETE = call

        return Store


class Commands:
    def __init__(self, root, adapter, config):
        self.root = root
        self.args = [adapter]
        self.config = str(root / "config.json")
        Path(self.config).write_text(json.dumps(config))
        self.target = config["scope"]["target"]

    def run(self, command, key, file, ok=True):
        proc = subprocess.run([*self.args, command, "--config", self.config, key, str(self.root / file)],
                              capture_output=True, stdin=subprocess.DEVNULL, timeout=30)
        require(plan.SENTINEL.encode() not in proc.stdout + proc.stderr)
        result = plan.api.decode(proc.stdout)
        require(proc.returncode == (0 if ok else 1), "unexpected " + command + " outcome")
        if not ok:
            require(result == {"error": "unavailable"})
        return result

    def admin(self, body, ok=True):
        (self.root / "admin.json").write_text(json.dumps(body))
        return self.run("admin", "--request", "admin.json", ok)

    def grant(self, level, revision, ok=True):
        grant = {"target": self.target, "owner": "mira", "level": level, "tenant": "shop",
                 "expiresAt": int(time.time()) + 600, "revision": revision}
        self.admin({"set": {"grant": grant, "reason": "private trial"}}, ok)

    def handoff(self, revision):
        fence = self.admin({"fence": {}})["fence"]
        token(self.root, "owner", {"owner": "mira", "target": self.target, "tenant": "shop",
                                   "revision": revision, "fence": fence, "previousWriterStopped": True,
                                   "privateSetting": True, "admissionTested": True})

    def actor(self, revision, request="status", ok=True, target=None, tenant="shop", allow=True):
        token(self.root, "policy", {"subject": "ana", "target": target or self.target, "tenant": tenant,
                                    "grantRevision": revision, "request": request}, allow)
        return self.run("actor", "--token", "policy.jwt", ok)

    def preview(self, change, ok=True):
        return self.actor(change["grantRevision"], {"preview": {"change": change}}, ok).get("digest")

    def issue(self, change, digest, ok=True):
        return self.actor(change["grantRevision"], {"dispatch": {"change": change, "digest": digest,
                            "approvalId": "approval-" + change["operation"]}}, ok)


def trial(binary, sha256, adapter):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        cluster = Cluster()
        cluster.install(binary, sha256, "west")
        first = cluster.objects[SLOTS + "1"]["metadata"]["uid"]
        setting = cluster.objects[CM]["metadata"]["uid"]
        target = {"release": "west", "installationUid": first + "." + setting,
                  "clusterUid": "kube-system-uid", "namespaceUid": "apps-uid"}
        authority(root, "policy")
        authority(root, "owner")
        with ThreadingHTTPServer(("127.0.0.1", 0), cluster.handler()) as server:
            server.socket = tls(root).wrap_socket(server.socket, server_side=True)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                cfg = {"api": {"url": "https://127.0.0.1:" + str(server.server_port),
                               "ca": str(root / "ca.pem"), "identity": str(root / "client.pem")},
                       "scope": {"namespace": "apps", "runnerNamespace": "jobs", "runnerNamespaceUid": "jobs-uid",
                                 "target": target}, "database": str(root / "grants.db"),
                       "renderer": {"binary": binary, "sha256": sha256, "helper": str(plan.ROOT / "plan.py")},
                       "policyKeys": str(root / "policy.json"), "ownerKeys": str(root / "owner.json"),
                       "handoff": str(root / "owner.jwt")}
                cli = Commands(root, adapter, cfg)
                cli.actor(1, ok=False)
                cluster.install(binary, sha256, "east")
                rendered = subprocess.check_output([adapter, "render", "--namespace", "apps", "--release", "west",
                                                     "--runner-namespace", "jobs"])
                cluster.populate(plan.api.decode(rendered))
                sibling = copy.deepcopy({k: v for k, v in cluster.objects.items() if "east" in k})
                cli.grant("readOnly", 1)
                require(cli.actor(1) == {"release": "west", "revision": 1, "health": "healthy"})
                cli.actor(1, ok=False, tenant="other")
                cli.actor(1, ok=False, allow=False)
                for other in ("east", "missing"):
                    cli.actor(1, ok=False, target=dict(target, release=other))
                upgrade = {"target": target, "operation": "upgrade", "expectedRevision": 1, "grantRevision": 1,
                           "action": {"upgrade": {"chartDigest": plan.CHART_DIGEST,
                                                  "valuesDigest": plan.api.sha(plan.VALUES.read_bytes())}}}
                cli.preview(upgrade, ok=False)
                cli.grant("fullControl", 2, ok=False)
                cli.handoff(2)
                policy = (root / "policy.json").read_bytes()
                duplicate = plan.api.decode((root / "owner.json").read_bytes())
                duplicate["keys"][0]["kid"] = "other-id"
                (root / "policy.json").write_text(json.dumps(duplicate))
                cli.grant("fullControl", 2, ok=False)
                (root / "policy.json").write_bytes(policy)
                cli.grant("fullControl", 2)
                upgrade["grantRevision"] = 2
                first_plan = cli.preview(upgrade)
                cluster.objects[POLICY]["spec"]["failurePolicy"] = "Ignore"
                cli.issue(upgrade, first_plan, ok=False)
                cluster.objects[POLICY]["spec"]["failurePolicy"] = "Fail"
                cluster.objects[CM]["metadata"]["resourceVersion"] = "31"
                cli.issue(upgrade, first_plan, ok=False)
                require(not cluster.writes)
                cli.issue(upgrade, cli.preview(upgrade))
                require(cli.actor(2)["revision"] == 2 and cluster.objects[CM]["data"] == {"value": "upgrade"})
                rollback = dict(upgrade, operation="rollback", expectedRevision=2, action={"rollback": {"revision": 1}})
                cli.issue(rollback, cli.preview(rollback))
                require(cli.actor(2)["revision"] == 3 and cluster.objects[CM]["data"] == {"value": "initial"})
                pending = dict(upgrade, operation="uninstall", expectedRevision=3, action="uninstall")
                digest = cli.preview(pending)
                before = copy.deepcopy(cluster.objects)
                cli.grant("readOnly", 3)
                cli.issue(pending, digest, ok=False)
                require(cluster.objects == before)
                require(cli.actor(3)["revision"] == 3)
                cluster.install(binary, sha256, "west")
                cli.actor(3, ok=False)
                cluster.objects = copy.deepcopy(before)
                ns = cluster.objects["/api/v1/namespaces/apps"]["metadata"]
                ns["uid"] = "replacement"
                cli.actor(3, ok=False)
                ns["uid"] = "apps-uid"
                cli.grant("none", 4)
                cli.actor(3, ok=False)
                require(cluster.objects == before)
                cli.handoff(5)
                cli.grant("fullControl", 5)
                pending["grantRevision"] = 5
                digest = cli.preview(pending)
                count = len(cluster.writes)
                cluster.drop = True
                cli.issue(pending, digest, ok=False)
                cli.issue(pending, digest, ok=False)
                require(len(cluster.writes) == count + 1)
                # Only a separately issued operation could delete a release.
                require(not cluster.bad and sibling == {k: v for k, v in cluster.objects.items() if "east" in k})
                require(len(cli.admin({"audit": {}})) == 10)
                print("Private mTLS Helm grant, upgrade, rollback, withdrawal and lost-response checks passed.")
            finally:
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    for opt in ("binary", "sha256", "adapter"):
        args.add_argument("--" + opt, required=True)
    trial(**vars(args.parse_args()))
