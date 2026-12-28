#!/usr/bin/env python3
"""Exercise profile upgrade, failed startup, drain, rollback and removal on loopback."""
import argparse
import base64
from contextlib import contextmanager
import copy
import errno
import http.client
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builds import digest, verify
from management import Trial, require

IP = "127.0.0.1"
PROPOSAL = {"requestKey": "west-demo-1", "action": "inventory.reserve@1",
            "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
            "arguments": {"sku": "SKU-42", "quantity": 3},
            "purpose": {"id": "fulfil-R-17", "revision": 1}}


def closed(port):
    with socket.socket() as sock:
        sock.settimeout(1)
        require(sock.connect_ex((IP, port)) == errno.ECONNREFUSED, "listener still active or unreachable")


@contextmanager
def coordinator(t):
    start = time.monotonic()
    process = subprocess.Popen([t.binary, "coordinator", "--config", "site.json"], cwd=t.root, env=t.env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    try:
        while time.monotonic() - start < 8:
            require(process.poll() is None, "coordinator exited before readiness")
            try:
                settings = t.request("ops", "integrations")
                break
            except ConnectionRefusedError:
                time.sleep(0.01)
        else:
            raise RuntimeError("coordinator did not become ready")
        yield settings, process.pid, time.monotonic() - start
        require(process.poll() is None, "coordinator stopped during trial")
    finally:
        if process.poll() is None:
            process.kill()
        process.wait(timeout=5)
        closed(t.port)


def enroll(t):
    invite = t.request("ops", "invitations", {"subject": "user/mira"})
    t.request("mira", "invitations/accept", {"token": invite["token"]})
    for actor in ("agent/support", "service/inventory", "service/stock"):
        staged = t.request("ops", "actors", {"actor": actor, "owner": "user/mira", "requestKey": actor}, 202)
        t.request("mira", f"ownership/{staged['id']}/accept", {"revision": staged["revision"]})


def manager(binary, root):
    t = Trial(binary, root)
    # The optional child grant catalog is a separate management-only enrollment.
    del t.site["childRights"]
    del t.transport["a2a"]
    t.configure()
    (t.root / "site.json").write_text(json.dumps(t.site))
    return t


def jwks(t, label):
    private = label + ".key"
    t.openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", private)
    # X9.62 uncompressed point at the end of an OpenSSL P-256 SubjectPublicKeyInfo.
    point = t.openssl("pkey", "-in", private, "-pubout", "-outform", "DER")[-65:]
    require(len(point) == 65 and point[0] == 4, "expected uncompressed P-256 point")

    def enc(part):
        return base64.urlsafe_b64encode(part).rstrip(b"=").decode()

    path = label + ".json"
    (t.root / path).write_text(json.dumps({"keys": [{"alg": "ES256", "kty": "EC", "crv": "P-256",
        "use": "sig", "kid": label, "x": enc(point[1:33]), "y": enc(point[33:])}]}))
    return path


def enable(t):
    for i, role in enumerate(("connector", "runner", "gateway", "verifier"), 50):
        t.enroll(role, role, i)
        t.pins[role].pop("verifiedAt", None)
        t.pins[role]["subject"] = "service/" + role
    with socket.socket() as sock:
        sock.bind((IP, 0))
        port = sock.getsockname()[1]
    require(t.port != port, "unexpected port reuse")
    endpoint = f"{IP}:{port}"
    t.transport.update(internalListen=endpoint, allowedHosts=[t.transport["listen"], endpoint])
    t.configure()
    config = dict(t.site, profile="trusted-http", gatewayKeys=jwks(t, "bridge-signer"),
                  verifierKeys=jwks(t, "site-signer"), evidence="proofs.json",
                  placement={"clusterUid": "fixture", "namespace": "actors-jobs", "namespaceUid": "jobs",
                             "node": "fixture", "route": "inventory", "bridge": "10.42.0.1:9443",
                             "image": "example.test/worker@sha256:" + "a" * 64})
    # No cluster keys, host grants or dispatch authority exist in this fixture.
    (t.root / "proofs.json").write_text("{}")
    return config, port


def failed_start(t, config, port, *, active=False):
    (t.root / "site.json").write_text(json.dumps(config))
    # Offline preflight checks configuration, never opens the live journal.
    t.check(active)
    proc = subprocess.run([t.binary, "coordinator", "--config", "site.json"], cwd=t.root, env=t.env,
                          timeout=8, stdin=subprocess.DEVNULL, capture_output=True)
    require(proc.returncode == 1, "bad startup did not fail cleanly")
    if active:
        require(b"drain active Jobs before disabling the runner" in proc.stderr,
                "premature downgrade failed for the wrong reason")
    closed(t.port)
    closed(port)


def backup(root):
    # Use an up-to-date offline copy of both databases. No earlier backup
    # can independently prove what was issued or revoked after its capture.
    copies = []
    for name in ("journal.db", "enrollment.db"):
        source = sqlite3.connect((root / name).as_uri() + "?mode=ro", uri=True)
        target = sqlite3.connect(root / ("restored-" + name))
        try:
            source.backup(target)
            require(target.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "invalid database copy")
        finally:
            source.close()
            target.close()
        copies.append("restored-" + name)
    return copies


@contextmanager
def unrelated():
    class Health(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"unrelated")

    with HTTPServer((IP, 0), Health) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        observed = []

        def probe(stage):
            # Do not resolve or contact any external destination. Only check
            # the host's own localhost mapping and the private sentinel.
            addresses = socket.getaddrinfo("localhost", None, socket.AF_INET, socket.SOCK_STREAM)
            require(addresses and all(a[4][0] == IP for a in addresses), "unexpected localhost mapping")
            conn = http.client.HTTPConnection(*server.server_address, timeout=2)
            try:
                conn.request("GET", "/health")
                response = conn.getresponse()
                require(response.status == 200 and response.read() == b"unrelated", "sentinel interrupted")
            finally:
                conn.close()
            observed.append(stage)

        try:
            yield probe, observed
        finally:
            server.shutdown()
            thread.join(timeout=3)


def exercise(t, candidate, probe, startup):
    current = t.binary
    management = copy.deepcopy((t.pins, t.transport))
    request = {"requestKey": "site-rollout", "actor": "agent/support", "actorVersion": 1,
               "profile": "trusted", "deadline": int(time.time()) + 240, "proposal": PROPOSAL}
    preview = t.check(True)
    require(not preview["dispatch"] and not list(t.root.glob("*.db*")), "preflight changed state")
    with coordinator(t) as (info, _, seconds):
        startup["management"] = seconds
        require(not info["dispatch"] and not info["permissions"], "unexpected authority")
        enroll(t)
        t.request("ana", "runs", request, 403)
        probe("management")
    t.binary = candidate
    config, port = enable(t)
    internal = copy.copy(t)
    internal.port = port
    failed_start(t, dict(config, verifierKeys=config["gatewayKeys"]), port)
    failed_start(t, dict(config, evidence="missing.json"), port)
    probe("failedStartup")
    (t.root / "site.json").write_text(json.dumps(config))
    preview = t.check(True)
    require(preview["profile"] == "trusted-http" and preview["podManagement"]["directPodAccess"] is False,
            "unexpected trusted profile")
    with coordinator(t) as (info, _, seconds):
        startup["trustedHttp"] = seconds
        require(info["profile"] == "trusted-http", "wrong profile")
        probe("trustedHttp")
        t.request("runner", "assignments", expected=403)
        internal.request("ana", "assignments", expected=403)
        run = t.request("ana", "runs", request, 202)
        key = run["runId"]
        require(internal.request("runner", "assignments")["items"] == [], "assignment before review")
        vote = {"revision": run["revision"], "digest": run["digest"], "decision": "approve"}
        path = "requests/" + key + "/decisions"
        t.request("ana", path, vote, 403)
        t.request("lee", path, vote)
        assigned, = internal.request("runner", "assignments")["items"]
        require(assigned["phase"] == "assigned" and assigned["run"] == key, "unexpected launch")
        require(internal.request("verifier", "assignments")["items"] == [assigned], "wrong observer snapshot")
        base = "attempts/" + assigned["attempt"]
        internal.request("gateway", base + "/readiness", {"projection": "unsigned"}, 403)
        internal.request("connector", "operations", {"attempt": assigned["attempt"], "proposal": PROPOSAL}, 403)
        status = t.request("ana", "runs/" + key)
        stopped = t.request("ana", "runs/" + key + "/cancel", {"revision": status["revision"]})["cleanup"]
        require(stopped["activationWithheld"] and stopped["phase"] == "stopping", "activation was possible")
    # Interrupt the drain before the runner acknowledgment. No Job, Pod or
    # account was created. Only simulate the runner's empty-set observation.
    execution = t.pins, t.transport
    t.pins, t.transport = management
    t.configure()
    failed_start(t, t.site, port, active=True)
    t.pins, t.transport = execution
    t.configure()
    (t.root / "site.json").write_text(json.dumps(config))
    probe("drainRestart")
    with coordinator(t) as (_, _, seconds):
        startup["drainRestart"] = seconds
        require(internal.request("runner", "assignments")["items"] == [stopped], "rollback lost cancellation")
        observation = {"generation": stopped["generation"], "revision": stopped["revision"],
                       "observedAt": int(time.time()), "event": {"type": "cleaned"}}
        internal.request("verifier", base + "/observations", observation, 403)
        cleaned = internal.request("runner", base + "/observations", observation)
        require(cleaned["phase"] == "cleaned" and cleaned["outcome"] == "cancelled", "unclean shutdown")
        for role in ("runner", "verifier"):
            require(internal.request(role, "assignments")["items"] == [], "outstanding assignment")
        state = t.tool("operation_get", {"id": key})
        require(state["status"] == "cancelled" and not any(state["balances"].values())
                and not state["receipts"], "uncertain effect or unsettled hold")
        events = t.request("ops", "events?cursor=0")["items"]
        require(events, "missing evidence")
    closed(port)
    t.binary = current
    t.pins, t.transport = management
    t.configure()
    for stage in ("rollback", "restore"):
        if stage == "restore":
            t.site["database"], t.transport["enrollmentDb"] = backup(t.root)
            t.configure()
        (t.root / "site.json").write_text(json.dumps(t.site))
        require(not t.check(True)["dispatch"], "rollback left dispatch enabled")
        with coordinator(t) as (info, _, seconds):
            startup[stage] = seconds
            closed(port)
            require(not info["dispatch"] and not info["permissions"], "execution authority retained")
            for role in ("runner", "gateway", "connector", "verifier"):
                t.request(role, "integrations", expected=403)
            t.request("ana", "runs", request, 403)
            require(t.tool("operation_get", {"id": key}) == state, "changed retained authority or settlement")
            require(t.request("ops", "events?cursor=0")["items"][:len(events)] == events, "lost audit evidence")
            probe(stage)
    return key


def run(current, candidate, builds=None, candidate_builds=None):
    timing = {}
    starts = {}
    if builds is not None:
        timing["builds"] = {"baseline": verify("coordinator", current, builds),
                            "candidate": verify("coordinator", candidate, candidate_builds if candidate_builds is not None else builds)}
        timing["startupSeconds"] = starts
    with unrelated() as (probe, observed):
        probe("before")
        with tempfile.TemporaryDirectory(prefix="actors-rollout-") as directory:
            root = Path(directory)
            t = manager(current, root)
            key = exercise(t, candidate, probe, starts)
        require(not root.exists(), "temporary installation retained")
        closed(t.port)
        probe("removed")
    baseline, upgrade = digest(current), digest(candidate)
    if timing:
        require(baseline == timing["builds"]["baseline"]["sha256"] and upgrade == timing["builds"]["candidate"]["sha256"],
                "release changed during rollout")
    return {"scope": "private coordinator profile lifecycle", "baselineSha256": baseline,
            "candidateSha256": upgrade, "binaryUpgrade": baseline != upgrade,
            "failedStarts": 3, "prematureDowngradeDenied": True, "cleanedRun": key, "activationWithheld": True, "claims": 0,
            **timing, "sentinelChecks": observed, "restored": "latest drained SQLite copy",
            "removed": True, "unsupported": ["cluster installation and removal", "cluster DNS and API downtime",
                "Job execution", "historical or unplanned restore", "continuous availability"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--candidate", type=Path, help="separately built compatible candidate binary")
    parser.add_argument("--builds", type=Path, help="enable startup timing with verified optimized releases")
    parser.add_argument("--candidate-builds", type=Path, help="release manifest for a different candidate")
    args = parser.parse_args()
    if args.candidate_builds and not (args.builds and args.candidate):
        parser.error("--candidate-builds requires --builds and --candidate")
    print(json.dumps(run(args.binary.resolve(strict=True), (args.candidate or args.binary).resolve(strict=True),
                         json.loads(args.builds.read_bytes()) if args.builds else None,
                         json.loads(args.candidate_builds.read_bytes()) if args.candidate_builds else None)))
