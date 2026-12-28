"""Exercise the real offline recovery CLI and bring up fresh, isolated API servers."""

from contextlib import ExitStack, closing
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import resource
import shutil
import sqlite3
import sys
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

from drill import admin_context, check, environment, serve


def api(server, path, body=None):
    url, root, _ = server
    client = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=admin_context(root)))
    request = urllib.request.Request(
        url + path,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"})
    try:
        with client.open(request, timeout=100) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        reason = json.load(error).get("message", "no diagnostic")
        raise RuntimeError(f"{path} returned {error.code}: {reason}") from error


def management(server, path, body=None):
    return api(server, "/apis/server.litek8s.dev/v1/" + path, body)


def assess(server):
    cluster = api(server, "/api/v1/namespaces/kube-system")["metadata"]["uid"]
    path = "/apis/fleet.litek8s.dev/v1alpha1/nodeassessments"
    request = dict(clusterId=cluster, machineId="host1", nodeName="worker1",
                   role="worker", operationId="enroll-1", generation=1, action="Join")
    for expected, cluster_id in [("Accept", cluster), ("Refuse", "stale")]:
        request["clusterId"] = cluster_id
        response = api(server, path, request)
        if (response["decision"] != expected or not response["preview"]
                or response["clusterId"] != cluster or response["request"]["operationId"] != "enroll-1"):
            raise RuntimeError("unexpected fleet preview response")


def reserve(server):
    """Prebind a static volume. The test application owns the detached export."""
    claim = api(server, "/api/v1/namespaces/default/persistentvolumeclaims", {
        "apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": "ledger"},
        "spec": {"volumeName": "ledger", "storageClassName": "", "accessModes": ["ReadWriteOnce"],
                 "resources": {"requests": {"storage": "1Mi"}}}})
    ref = {"name": "ledger", "namespace": "default", "uid": claim["metadata"]["uid"]}
    volume = api(server, "/api/v1/persistentvolumes", {
        "apiVersion": "v1", "kind": "PersistentVolume", "metadata": {"name": "ledger"},
        "spec": {"claimRef": ref, "capacity": {"storage": "1Mi"}, "accessModes": ["ReadWriteOnce"],
                 "persistentVolumeReclaimPolicy": "Retain",
                 "hostPath": {"path": "/var/lib/litek8s-drill/ledger"}}})
    return volume["metadata"]["uid"], ref["uid"]


def application(database, expected):
    """Serve only the staged SQLite file, in read-only mode, over loopback."""
    class Ledger(BaseHTTPRequestHandler):
        def do_GET(self):
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                entries = db.execute("SELECT name, uid FROM entries ORDER BY rowid").fetchall()
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(entries).encode())

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Ledger) as server:
        server.timeout = 10
        thread = threading.Thread(target=server.handle_request)
        thread.start()
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        try:
            with client.open(f"http://127.0.0.1:{server.server_port}/entries", timeout=10) as response:
                if json.load(response) != expected:
                    raise RuntimeError("restored application returned different entries")
        finally:
            thread.join()


def voters(stack, binary, root, prefix):
    first = stack.enter_context(serve(binary, root / (prefix + "0"), init=True))
    return [first] + [stack.enter_context(serve(binary, root / (prefix + str(i)), leader=first))
                      for i in (1, 2)]


def membership(peers):
    deadline = time.monotonic() + 30
    names = {peer[1].name for peer in peers}
    while time.monotonic() < deadline:
        for peer in peers:
            state = management(peer, "servers")
            members = state["servers"]
            if (state["raft"] == "ok" and len(members) == 3
                    and {v["name"] for v in members if v["voter"]} == names
                    and all((v.get("matched") or 0) >= state["applied"] for v in members)
                    and any(v["leader"] and v["name"] == peer[1].name for v in members)):
                # A leader can report a matched log before the successor
                # applies the membership change. Require all local views to
                # agree on the term, voters, leader and committed prefix.
                views = [management(other, "servers") for other in peers]
                if all(view["raft"] == "ok" and view["term"] == state["term"]
                       and view["applied"] >= state["applied"]
                       and {v["name"] for v in view["servers"] if v["voter"]} == names
                       and [v["name"] for v in view["servers"] if v["leader"]] == [peer[1].name]
                       for view in views):
                    return peer, state
        time.sleep(.2)
    raise TimeoutError("three voters did not confirm the current committed writes")


def qualify(binary, root, raft):
    source = root / "source"
    source.mkdir()
    option = ["--raft"] if raft else []
    started = time.monotonic()
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    report = {"storage": "raft" if raft else "wal"}
    with ExitStack() as stack:
        peers = (voters(stack, binary, source, "original") if raft
                 else [stack.enter_context(serve(binary, source / "original0"))])
        assess(peers[-1])
        volume_uid, claim_uid = reserve(peers[0])
        # Retain each API-assigned UID so substituting a new object fails the drill.
        ledger = {"entry-0": peers[0][2]("entry-0", write=True)}
        selected = peers[0]
        if raft:
            current, status = membership(peers)
            leader = next(s for s in status["servers"] if s["leader"])
            target = next(s for s in status["servers"] if not s["leader"])
            request = {"term": status["term"], "leader": leader["id"], "target": target["id"]}
            start = time.monotonic()
            management(current, "handoff", request)
            selected, after = membership(peers)
            if selected[1].name != target["name"] or after["term"] <= status["term"]:
                raise RuntimeError("planned handoff did not elect the selected peer")
            report["handoff_seconds"] = time.monotonic() - start
            assess(current)
        for i in range(1, 7):
            name = f"entry-{i}"
            ledger[name] = peers[i % len(peers)][2](name, write=True)
        entries = [[name, uid] for name, (uid, _) in ledger.items()]
        database = source / "ledger.sqlite"
        with closing(sqlite3.connect(database)) as db:
            db.execute("CREATE TABLE entries(name TEXT PRIMARY KEY, uid TEXT)")
            db.executemany("INSERT INTO entries VALUES(?,?)", entries)
            db.commit()
        checksum = hashlib.sha256(database.read_bytes()).hexdigest()
        dump = source / "application.json"
        dump.write_text(json.dumps(entries))
        if raft:
            barrier = management(selected, "snapshot", {})
        data = selected[1] / "data"
    key = root / "key"
    key.write_bytes(os.urandom(32))
    key.chmod(0o600)
    target = ["--set", root / "backup", "--key-file", key]

    def cli(*args, rejected=False):
        result = subprocess.run([binary, "server", "recovery", *args], env=environment(root),
                                capture_output=True, check=False, timeout=90, text=True)
        if rejected:
            if result.returncode <= 0:
                raise RuntimeError(f"expected clean rejection of {args[0]}")
            return
        if result.returncode:
            raise RuntimeError(f"{args[0]}: {result.stderr}")
        return json.loads(result.stdout)

    src = ["--data-dir", data, *option]
    inventory = cli("inventory", *src)
    volume = inventory["volumes"]["ledger"]
    if (volume["uid"], volume["claim_uid"], volume["claim"]) != (volume_uid, claim_uid, "default/ledger"):
        raise RuntimeError("bound volume identity changed")
    if raft and inventory["raft_index"] != barrier["raft_index"]:
        raise RuntimeError("offline snapshot differs from the published barrier")
    config = source / "configuration"
    config.write_text(json.dumps({"storage": report["storage"], "node": False}))
    config_digest = hashlib.sha256(config.read_bytes()).hexdigest()
    plan = root / "plan.json"
    point = str(len(ledger))
    disk = dict(path=str(database), point=point, reader="sqlite3", format="sqlite3", volume_uid=volume_uid)
    app = dict(path=str(dump), point=point, reader="ledger", format="json")
    plan.write_text(json.dumps(dict(revision=inventory["revision"], ca_sha256=inventory["ca_sha256"],
                                    configuration=str(config), last_write=len(ledger),
                                    volumes={"ledger": disk}, applications={"ledger": app})))
    manifest = cli("export", *src, *target, "--quiesced", "--plan", plan)
    if cli("verify", *target) != manifest or manifest["last_write"] != len(ledger):
        raise RuntimeError("inconsistent recovery manifest")
    # Nothing from the former cluster, including its PKI, is available after this point.
    shutil.rmtree(source)
    output = root / "staged"
    cli("restore", *target, "--output", output, rejected=True)
    wrong = root / "wrong-key"
    wrong.write_bytes(os.urandom(32))
    wrong.chmod(0o600)
    cli("restore", *target[:-1], wrong, "--output", output, "--fenced", rejected=True)
    # Simulate a torn copy, then replace it with the original encrypted record.
    record = root / "backup" / "manifest.v1"
    saved = record.read_bytes()
    record.write_bytes(saved[:-1])
    cli("restore", *target, "--output", output, "--fenced", rejected=True)
    record.write_bytes(saved)
    if output.exists():
        raise RuntimeError("rejected restore published a destination")
    restoring = time.monotonic()
    cli("restore", *target, "--output", output, "--fenced")
    if hashlib.sha256((output / "configuration").read_bytes()).hexdigest() != config_digest:
        raise RuntimeError("configuration mismatch")
    restored_db = output / "volumes" / "ledger"
    if (hashlib.sha256(restored_db.read_bytes()).hexdigest() != checksum
            or json.loads((output / "applications" / "ledger").read_text()) != entries):
        raise RuntimeError("volume or application export mismatch")
    application(restored_db, entries)
    (root / "fresh0").mkdir()
    (output / "server").rename(root / "fresh0" / "data")
    with ExitStack() as stack:
        restored = (voters(stack, binary, root, "fresh") if raft
                    else [stack.enter_context(serve(binary, root / "fresh0"))])
        if raft:
            _, new = membership(restored)
            if {s["id"] for s in status["servers"]} & {s["id"] for s in new["servers"]}:
                raise RuntimeError("restored cluster reused a former server ID")
        for peer in restored:
            if api(peer, "/api/v1/persistentvolumes/ledger")["metadata"]["uid"] != volume_uid:
                raise RuntimeError("restored volume identity changed")
            read = peer[2]
            for name, expected in ledger.items():
                check(read(name), expected)
        assess(restored[0])
        last = restored[-1][2]("after-recovery", write=True)
        for _, _, read in restored:
            check(read("after-recovery"), last)
        report.update(restore_seconds=time.monotonic() - restoring, members=len(restored),
                      volume_verified=True, application_http=200,
                      acknowledged=len(ledger), recovered=len(ledger))
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    report.update(elapsed_seconds=time.monotonic() - started,
                  litek8s_cpu_seconds=after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime)
    return report


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    for raft in (False, True):
        with tempfile.TemporaryDirectory() as directory:
            print(json.dumps(qualify(binary, Path(directory), raft)), flush=True)
