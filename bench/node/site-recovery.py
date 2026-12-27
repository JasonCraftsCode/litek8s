"""Joint recovery of a logical etcd export, API identity, Secret and local PVC.

Only for the disposable Ubuntu guests prepared by spec16-site-recovery.py.
The encryption policy and recovery key never enter the exported directory.
"""

import base64
import hashlib
import json
import os
import runpy
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
volume = runpy.run_path(str(HERE / "volume-recovery.py"))
request, obj, wait = (volume[k] for k in ("request", "obj", "wait"))
STATE, API, UNIT, BINARY, CLAIMS, PODS = (volume[k] for k in ("STATE", "API", "UNIT", "BINARY", "CLAIMS", "PODS"))
D = STATE / "drill"
KEYS = D / "keys"
POLICY = KEYS / "policy.yaml"
ENDPOINT = "https://127.0.0.1:2379"
PEER = "http://127.0.0.1:2380"
ETCD = [
    "--etcd-endpoints",
    ENDPOINT,
    "--etcd-prefix",
    "/site16",
    "--etcd-ca-file",
    D / "ca.crt",
    "--etcd-cert-file",
    D / "client.crt",
    "--etcd-key-file",
    D / "client.key",
    "--data-dir",
    API,
    "--encryption-provider-config",
    POLICY,
]
OPTIONS = ["--set", D / "set", "--key-file", KEYS / "backup"]
SECRET = "/api/v1/namespaces/default/secrets"
PV = "/api/v1/persistentvolumes/"
VOLUMES = STATE / "node/crun/volumes"


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def run(*cmd):
    return subprocess.check_output(cmd, cwd=D, timeout=60)


def recovery(action, *args):
    return json.loads(run(BINARY, "server", "recovery", action, *args))


def prepare():
    require(not API.exists() and not (STATE / "node").exists(), "expected fresh disposable host")
    D.mkdir(mode=0o700)
    (STATE / "node/crun").mkdir(parents=True)
    (STATE / "node/crun/images").symlink_to(HERE / "images")
    run(
        "openssl",
        "req",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-x509",
        "-days",
        "1",
        "-subj",
        "/CN=site",
        "-keyout",
        "ca.key",
        "-out",
        "ca.crt",
    )
    for name, usage in (("client", "clientAuth"), ("server", "serverAuth\nsubjectAltName=IP:127.0.0.1")):
        run(
            "openssl",
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=" + name,
            "-keyout",
            name + ".key",
            "-out",
            name + ".csr",
        )
        (D / "ext").write_text("extendedKeyUsage=" + usage + "\n")
        run(
            "openssl",
            "x509",
            "-req",
            "-days",
            "1",
            "-in",
            name + ".csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-extfile",
            "ext",
            "-out",
            name + ".crt",
        )
    run(
        "systemd-run",
        "--unit=site-etcd",
        HERE / "etcd",
        "--data-dir",
        D / "store",
        "--listen-client-urls",
        ENDPOINT,
        "--advertise-client-urls",
        ENDPOINT,
        "--listen-peer-urls",
        PEER,
        "--initial-advertise-peer-urls",
        PEER,
        "--initial-cluster",
        "default=" + PEER,
        "--cert-file",
        D / "server.crt",
        "--key-file",
        D / "server.key",
        "--trusted-ca-file",
        D / "ca.crt",
        "--client-cert-auth",
    )
    run(
        HERE / "etcdctl",
        "--endpoints",
        ENDPOINT,
        "--cacert",
        "ca.crt",
        "--cert",
        "client.crt",
        "--key",
        "client.key",
        "endpoint",
        "health",
    )


def start(ip):
    run(
        "systemd-run",
        "--unit=" + UNIT,
        "-p",
        "Delegate=yes",
        "-p",
        "KillMode=process",
        "-E",
        "LITEK8S_HOME=" + str(STATE / "home"),
        BINARY,
        "apiserver",
        "--storage-backend=etcd",
        *ETCD,
        "--listen=0.0.0.0:6443",
        "--runtime=crun",
        "--node-name=site16",
        "--node-dir",
        STATE / "node",
        "--node-ip",
        ip,
        "--kubeconfig=/root/litek8s.kubeconfig",
    )

    def online():
        require(run("systemctl", "show", UNIT, "-p", "MainPID", "--value").strip() != b"0", "API exited")
        try:
            return any(
                volume["work"]["ready"](n) and any(a["address"] == ip for a in n["status"]["addresses"])
                for n in request("/api/v1/nodes")["items"]
            )
        except OSError:
            return False

    wait(online, 60)


def record(database, number, data):
    # Independent SQLite application participant. Close its transaction
    # before exporting the file and check the committed row on reopen.
    db = sqlite3.connect(database)
    try:
        with db:
            db.execute("CREATE TABLE IF NOT EXISTS ledger (id INTEGER PRIMARY KEY, digest TEXT)")
            db.execute("INSERT INTO ledger VALUES (?, ?)", (number, hashlib.sha256(data).hexdigest()))
    finally:
        db.close()
    verify_record(database, number, data)


def verify_record(database, number, data):
    db = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)
    try:
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "database integrity")
        require(db.execute("SELECT * FROM ledger ORDER BY id DESC LIMIT 1").fetchone() ==
                (number, hashlib.sha256(data).hexdigest()), "database and volume points differ")
    finally:
        db.close()


def seed():
    KEYS.mkdir()
    (KEYS / "backup").write_bytes(os.urandom(32))
    POLICY.write_text(
        "apiVersion: apiserver.config.k8s.io/v1\nkind: EncryptionConfiguration\nresources:\n"
        "- resources: [secrets]\n  providers:\n  - aesgcm:\n      keys:\n      - name: site\n"
        "        secret: " + base64.b64encode(os.urandom(32)).decode() + "\n"
    )
    start("192.168.77.52")
    claims = {}
    for name in ("ledger", "receipts"):
        claims[name] = request(CLAIMS, "POST", obj("PersistentVolumeClaim", name, {
            "storageClassName": "local-path",
            "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": "1Mi"}},
        }))["metadata"]["uid"]
    data = os.urandom(32).hex().encode()
    digest = hashlib.sha256(data).hexdigest()
    secret = request(
        SECRET,
        "POST",
        {
            "kind": "Secret",
            "apiVersion": "v1",
            "metadata": {"name": "ledger"},
            "data": {"digest": base64.b64encode(digest.encode()).decode()},
        },
    )
    live = volume["pod"]("writer", "printf %s " + data.decode() +
                         " > /www/index.html; sha256sum /www/index.html > /receipts/last; sync", data, receipts=True)
    record(D / "ledger.db", 1, data)
    receipt = request(CLAIMS + "/receipts")["spec"]["volumeName"]
    name = request(CLAIMS + "/ledger")["spec"]["volumeName"]
    meta = dict(
        pv=name,
        volume=request(PV + name)["metadata"]["uid"],
        claim=claims["ledger"],
        receipt=dict(pv=receipt, volume=request(PV + receipt)["metadata"]["uid"], claim=claims["receipts"]),
        secret=secret["metadata"]["uid"],
        digest=digest,
        writer=live,
    )
    (D / "point").write_text(json.dumps(meta))
    request(PODS + "/writer", "DELETE", {})
    wait(lambda: not request(PODS)["items"] and not volume["SHIMS"].read_text().strip(), 45)
    run("systemctl", "stop", UNIT)


def export():
    meta = json.loads((D / "point").read_text())
    pv = meta["pv"]
    payload = VOLUMES / ("litek8s-pv-" + pv) / "index.html"
    require(hashlib.sha256(payload.read_bytes()).hexdigest() == meta["digest"], "changed data")
    receipt = meta["receipt"]
    proof = VOLUMES / ("litek8s-pv-" + receipt["pv"]) / "last"
    require(proof.read_text().split() == [meta["digest"], "/www/index.html"], "inconsistent volumes")
    verify_record(D / "ledger.db", 1, payload.read_bytes())
    archive = D / "archive"
    if not archive.exists():
        run(BINARY, "storage", "export-etcd", "--output", archive, *ETCD)
    source = ["--data-dir", API, "--etcd-archive", archive, "--encryption-provider-config", POLICY]
    info = recovery("inventory", *source)
    plan = D / "plan"
    plan.write_text(
        json.dumps(
            {
                "revision": info["revision"],
                "ca_sha256": info["ca_sha256"],
                "configuration": str(D / "point"),
                "last_write": 1,
                "applications": {
                    "ledger": {"path": str(D / "ledger.db"), "point": "1", "reader": "sqlite3", "format": "sqlite"}
                },
                "volumes": {
                    pv: {
                        "path": str(payload),
                        "volume_uid": meta["volume"],
                        "point": "1",
                        "reader": "busybox",
                        "format": "text",
                    }
                },
            }
        )
    )
    incomplete = subprocess.run([BINARY, "server", "recovery", "export", *source, "--quiesced", "--plan",
                                 plan, *OPTIONS], capture_output=True, timeout=60)
    require(incomplete.returncode and b"volume list differs from inventory" in incomplete.stderr,
            "missing volume was not rejected")
    spec = json.loads(plan.read_text())
    spec["volumes"][receipt["pv"]] = dict(path=str(proof), volume_uid=receipt["volume"],
                                           point="1", reader="sha256sum", format="text")
    plan.write_text(json.dumps(spec))
    manifest = recovery("export", *source, "--quiesced", "--plan", plan, *OPTIONS)
    require(manifest == recovery("verify", *OPTIONS), "manifest mismatch")
    archive.unlink()
    run("systemctl", "stop", "site-etcd")
    print(json.dumps(dict(point=meta, revision=info["revision"], ca=info["ca_sha256"])))


def restore():
    t = time.monotonic()
    staged = D / "staged"
    wrong = D / "wrong"
    wrong.write_bytes(os.urandom(32))
    for action in (["verify", *OPTIONS[:-1], wrong], ["restore", *OPTIONS, "--fenced", "--output", D / "unkeyed"]):
        try:
            recovery(*action)
        except subprocess.CalledProcessError:
            continue
        raise RuntimeError("missing or wrong key unexpectedly accepted")
    recovery("restore", *OPTIONS, "--fenced", "--output", staged, "--encryption-provider-config", POLICY)
    meta = json.loads((staged / "configuration").read_text())
    (staged / "server").rename(API)
    name = meta["pv"]
    root = VOLUMES / ("litek8s-pv-" + name)
    root.mkdir(parents=True)
    file = root / "index.html"
    (staged / "volumes" / name).rename(file)
    data = file.read_bytes()
    require(hashlib.sha256(data).hexdigest() == meta["digest"], "corrupt restored data")
    receipt = meta["receipt"]
    receipts = VOLUMES / ("litek8s-pv-" + receipt["pv"])
    receipts.mkdir()
    (staged / "volumes" / receipt["pv"]).rename(receipts / "last")
    database = staged / "applications/ledger"
    verify_record(database, 1, data)
    run(BINARY, "storage", "import-etcd", "--input", staged / "etcd.json", *ETCD)
    (staged / "etcd.json").unlink()
    start("192.168.77.53")
    secret = request(SECRET + "/ledger")
    require(
        secret["metadata"]["uid"] == meta["secret"]
        and base64.b64decode(secret["data"]["digest"]).decode() == meta["digest"]
        and request(CLAIMS + "/ledger")["metadata"]["uid"] == meta["claim"]
        and request(PV + name)["metadata"]["uid"] == meta["volume"]
        and request(CLAIMS + "/receipts")["metadata"]["uid"] == receipt["claim"]
        and request(PV + receipt["pv"])["metadata"]["uid"] == receipt["volume"],
        "identity or Secret changed",
    )
    live = volume["pod"]("restored", "sha256sum -c /receipts/last", data, receipts=True)
    require(
        live["pod"] != meta["writer"]["pod"] and live["container"] != meta["writer"]["container"],
        "expected fresh reader",
    )
    elapsed = time.monotonic() - t
    request(PODS + "/restored", "DELETE", {})
    wait(lambda: not request(PODS)["items"] and not volume["SHIMS"].read_text().strip(), 45)
    resumed = volume["pod"]("resumed", "printf x >>/www/index.html; sha256sum /www/index.html > /receipts/last; sync",
                            data + b"x", receipts=True)
    require((receipts / "last").read_text().split()[0] == hashlib.sha256(data + b"x").hexdigest(),
            "new receipt did not match")
    record(database, 2, data + b"x")
    require(file.read_bytes() == data + b"x", "new write was not durable")
    print(
        json.dumps(
            dict(
                reader=live,
                resumed=resumed,
                restore_to_http_s=elapsed,
                digest=meta["digest"],
                rejected_wrong_key=True,
                rejected_missing_policy=True,
                sql_engine=sqlite3.sqlite_version,
                last_transaction=2,
                rejected_missing_volume=True,
                acknowledged=1,
                recovered=1,
            )
        )
    )


if __name__ == "__main__":
    require(os.getuid() == 0 and os.environ.get("LITEK8S_SITE_FIXTURE") == "1", "disposable fixture only")
    os.umask(0o077)
    os.environ.update(LITEK8S_HOME=str(STATE / "home"), DOCKER_HOST="unix:///unused")
    {"prepare": prepare, "seed": seed, "export": export, "restore": restore}[sys.argv[1]]()
