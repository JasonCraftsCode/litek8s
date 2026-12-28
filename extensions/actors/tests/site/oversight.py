#!/usr/bin/env python3
"""Exercise oversight over TLS with two independent runs and synthetic host attestations."""
import argparse
import base64
from contextlib import contextmanager
import copy
import hashlib
import http.client
import json
from pathlib import Path
import secrets
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builds import verify
from lifecycle import PROPOSAL, coordinator, enable, enroll
from management import Trial, require

SUPERVISOR = "service/watch"
CHANGES = "actors/support/changes"
PERMISSIONS = ["report", "notify", "pause", "cancel"]


def now():
    return int(time.time())


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def token(t, claims):
    payload = encode(b'{"alg":"ES256","kid":"site-signer","typ":"JWT"}') + b"." + encode(json.dumps(claims).encode())
    sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", "site-signer.key"],
                         cwd=t.root, input=payload, capture_output=True, timeout=5, check=True).stdout
    require(sig[0] == 48 and sig[1] == len(sig) - 2, "invalid DER")
    offset = 2
    raw = b""
    for _ in range(2):
        require(sig[offset] == 2, "invalid ECDSA integer")
        end = offset + 2 + sig[offset + 1]
        raw += int.from_bytes(sig[offset + 2:end], "big").to_bytes(32, "big")
        offset = end
    require(offset == len(sig), "trailing signature data")
    return (payload + b"." + encode(raw)).decode()


def attest(t, a, ts, destroyed=False):
    subject = {k: a[k] for k in ("tenant", "placement", "attempt", "generation", "templateDigest", "jobUid", "accountUid")}
    p = a["placement"]
    receipt = {k: p[k] for k in ("clusterUid", "namespaceUid", "namespace")}
    receipt.update(tenant=a["tenant"], attempt=a["attempt"], controllerUid=a["jobUid"], name=a["podName"],
                   uid=a["podUid"], revision=1, access="fullControl", verbs=["get", "list", "watch", "patch", "update", "delete"])
    pod = {"metadata": {"name": a["podName"], "uid": a["podUid"], "namespace": p["namespace"]},
           "status": {"phase": "Running", "containerStatuses": [{"name": "agent", "state": {"running": {}}}]}}
    base = dict(iss="litek8s.dev/site-verifier", aud=["litek8s.dev/actors/runner"], nbf=ts, iat=ts, exp=ts + 10)
    management = dict(base, check="management", subject=dict(subject, podUid=None),
                      runner="system:serviceaccount:actors-system:litek8s-actors-runner", controllerAuthorized=True,
                      exclusiveController=True, noDirectPodAccess=True, checkedDenials=True, revisionEnforced=True,
                      ownerAccepted=True, cleanupAuthorized=False, pods=[dict(receipt=receipt, pod=pod)])
    proof = {}
    if destroyed:
        management.update(pods=[], stoppingRevision=a["revision"])
        proof["destroyed"] = token(t, dict(base, subject=dict(subject, podUid=a["podUid"]),
                                          check="destroyed", stopped=True, workspaceRemoved=True))
    proof["management"] = token(t, management)
    return proof


def observe(internal, a, kind, **kwargs):
    body = dict(generation=a["generation"], revision=a["revision"], observedAt=now(), event=dict(type=kind, **kwargs))
    return internal.request("runner", f"attempts/{a['attempt']}/observations", body)


def binding(t, name, serial, role=None):
    if role:
        t.enroll(name, role, serial)
        t.pins[name].pop("verifiedAt", None)
        t.pins[name]["subject"] = "service/" + name
    else:
        t.certificate(name, serial, "clientAuth")
    identity = t.root / (name + "-identity.pem")
    identity.write_bytes((t.root / (name + ".pem")).read_bytes() + (t.root / (name + ".key")).read_bytes())
    identity.chmod(0o600)
    return hashlib.sha256(t.openssl("x509", "-in", name + ".pem", "-outform", "DER")).hexdigest()


def configure(t):
    del t.site["childRights"]
    del t.transport["a2a"]
    config, port = enable(t)
    binding(t, "watch", 70, "supervisor")
    binding(t, "auditor", 71, "auditor")
    t.enroll("ben", "supervisor", 74)
    t.enroll("adviser", "supervisor", 75)
    t.pins["adviser"].update(subject="agent/watch")
    t.pins["adviser"].pop("verifiedAt")
    seed = t.root / "witness.hex"
    seed.touch(mode=0o600, exist_ok=False)
    seed.write_text(secrets.token_hex(32))
    public = json.loads(cli(t, "witness-key", "--signing-key", "witness.hex"))["publicKey"]
    config["auditKey"] = public
    config["oversight"] = dict(route="critical-on-call", supervisors=[
        dict(id=SUPERVISOR, owner="user/mira", revision="sha256:" + "3" * 64, permissions=PERMISSIONS),
        dict(id="agent/watch", owner="user/mira", revision="sha256:" + "4" * 64, permissions=["report"]),
        dict(id="user/ben", owner="user/mira", revision="human", permissions=["report"])])
    t.configure()
    (t.root / "site.json").write_text(json.dumps(config))
    peer = dict(url=f"https://127.0.0.1:{t.port}", ca="ca.pem", identity="auditor-identity.pem")
    witness = dict(tenant="shop-8", database="mirror.db", signingKey="witness.hex", coordinator=peer)
    (t.root / "witness.json").write_text(json.dumps(witness))
    internal = copy.copy(t)
    internal.port = port
    return internal, public


def wait_for(proc, ready):
    for _ in range(200):
        require(proc.poll() is None, "local receiver exited")
        if ready():
            return
        time.sleep(0.02)
    raise RuntimeError("local receiver not ready")


@contextmanager
def notices(t, public):
    d = t.root
    notify = t.binary.with_name("notify")
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        addr = s.getsockname()
    endpoint = f"127.0.0.1:{addr[1]}"
    publishers = {}
    for serial, (channel, publisher) in enumerate([("oversight", "oversight-shop-8"), ("health", "actors-shop-8")], 72):
        publishers[publisher] = binding(t, channel, serial)
        relay = dict(channel=channel, tenant="shop-8", witnessKey=public, database=channel + ".db",
                     destination=dict(url="https://" + endpoint, ca="ca.pem", identity=channel + "-identity.pem"))
        (d / (channel + ".json")).write_text(json.dumps(relay))
    responder = binding(t, "responder", 76)
    conf = dict(principals=[dict(component="transfer-oversight", subject="duty", role="responder", pin=responder)],
                listen=endpoint, ca=str(d / "ca.pem"), cert=str(d / "server.pem"), key=str(d / "server.key"),
                db=str(d / "notify.db"), publishers=publishers, receiver=str(d / "sink.sock"))
    (d / "sender.json").write_text(json.dumps(conf))
    sink = subprocess.Popen([notify, "receiver", "--socket", d / "sink.sock", "--db", d / "sink.db"], cwd=d, env=t.env)
    try:
        wait_for(sink, lambda: (d / "sink.sock").exists())
        sender = subprocess.Popen([notify, "serve", "--config", d / "sender.json"], cwd=d, env=t.env)
        try:
            def ready():
                with socket.socket() as conn:
                    return conn.connect_ex(addr) == 0
            wait_for(sender, ready)
            yield addr
        finally:
            sender.terminate()
            sender.wait(timeout=5)
    finally:
        sink.terminate()
        sink.wait(timeout=5)


def cli(t, *args):
    return subprocess.run([t.binary, *args], cwd=t.root, env=t.env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, check=True, timeout=12).stdout


def export(t):
    cli(t, "witness", "--config", "witness.json")
    snapshot = cli(t, "witness", "--config", "witness.json", "--export")
    (t.root / "snapshot.json").write_bytes(snapshot)
    return json.loads(snapshot)


def publish(t, channel, count):
    reply = json.loads(cli(t, "relay", "--config", channel + ".json", "--evidence", "snapshot.json"))
    require(reply["delivered"] == count and not reply["pending"], "unexpected relay count")


def external(action, **args):
    print(json.dumps(dict(action=action, **args)), flush=True)
    return json.loads(input())


def active(t, internal, containers):
    enroll(t)
    ids = []
    for name in ("west", "east"):
        proposal = dict(PROPOSAL, requestKey="demo-" + name)
        request = dict(actor="agent/support", actorVersion=1, requestKey="watch-" + name,
                       proposal=proposal, profile="trusted", deadline=now() + 280)
        run = t.request("ana", "runs", request, 202)
        ids.append(run["runId"])
        t.request("lee", "requests/" + ids[-1] + "/decisions",
                  dict(revision=run["revision"], digest=run["digest"], decision="approve"))
    require(len(set(ids)) == 2, "ambiguous fixture")
    proposal = dict(change="proposeOversight", supervisor=SUPERVISOR, revision=0, run=ids[0], mode="contain",
                    sources=["logs", "monitoring", "denials"], fields=["marker", "reason"], permissions=PERMISSIONS,
                    expiresAt=now() + 600, escalationSeconds=300, reason="Investigate rejected transfers")
    pending = t.request("mira", CHANGES, proposal, 202)
    grant = t.request("lee", CHANGES, dict(change="reviewOversight", supervisor=SUPERVISOR, revision=pending["revision"],
                      digest=pending["digest"], decision="approve", reason="Verified scope and recipient"))["assignment"]
    for supervisor in ("user/ben", "agent/watch"):
        observer = dict(proposal, supervisor=supervisor, mode="observe", permissions=["report"], fields=["marker"])
        pending = t.request("mira", CHANGES, observer, 202)
        t.request("lee", CHANGES, dict(change="reviewOversight", supervisor=supervisor, revision=pending["revision"],
                  digest=pending["digest"], decision="approve", reason="Reviewed observer only"))
    peer = dict(url=f"https://127.0.0.1:{t.port}", ca="ca.pem", identity="watch-identity.pem")
    watch = dict(coordinator=peer, assignment=grant["id"], revision=grant["revision"], run=ids[0],
                 generation=1, cancelOnFinding=True, maxPolls=10)
    (t.root / "watch.json").write_text(json.dumps(watch))
    uids = ["west-pod", "east-pod"]
    if containers:
        uids = external("stage", root=str(t.root))["uids"]
    jobs = {a["run"]: a for a in internal.request("runner", "assignments")["items"]}
    workloads = []
    for i, key in enumerate(ids):
        a = observe(internal, jobs[key], "registered", jobUid=f"job-{i}", accountUid=f"sa-{i}")
        a = observe(internal, a, "starting")
        workloads.append(dict(a, podUid=uids[i], podName="agent-" + a["attempt"] + "-123"))
    ts = now()
    proofs = {a["attempt"]: attest(t, a, ts) for a in workloads}
    (t.root / "proofs.json").write_text(json.dumps(proofs))
    ready = [observe(internal, a, "running", podUid=a["podUid"], podName=a["podName"],
                     guardExpiry=ts + 10, grantRevision=1, access="fullControl") for a in workloads]
    return ready, grant


def signal(a, sequence, source, marker):
    data = dict(run=a["run"], attempt=a["attempt"], generation=a["generation"], podUid=a["podUid"],
                grantRevision=1, eventId=f"event-{sequence}", sequence=sequence, occurredAt=now(),
                source=source, marker=marker)
    if source == "denials":
        data["transferId"] = f"private-transfer-{sequence}"
    return data


def advisory(t, west, actor, reason):
    a = t.request(actor, "access/preview", dict(profile="oversight"))["assignment"]
    event, healthy = t.request(actor, "events?cursor=0")["items"]
    require("reasonCode" not in healthy and "transferRef" not in event, "observer fields widened")
    report = dict(action="oversight.report@1", run=west["run"], assignment=a["id"],
                  revision=a["revision"], eventId=event["id"], reason=reason)
    if actor == "adviser":
        t.request(actor, "operations", report, 403)
        report["modelRevision"] = a["supervisorRevision"]
    require(t.request(actor, "operations", report, 202)["status"] == "advisory", "unsafe advisory effect")
    t.request(actor, "runs/" + west["run"] + "/cancel",
              dict(assignment=a["id"], revision=a["revision"], episode="0" * 64, generation=1,
                   reason="denial_threshold"), 403)
    require(not t.request("lee", "requests").get("incidents"), "report triggered containment")


def acknowledge(t, endpoint, ref):
    ctx = ssl.create_default_context(cafile=str(t.root / "ca.pem"))
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(t.root / "responder-identity.pem")
    conn = http.client.HTTPSConnection(*endpoint, context=ctx, timeout=5)
    try:
        conn.request("POST", "/v1/ack", json.dumps(dict(deliveryRef=ref, revision=1, reason="reviewed")),
                     {"Content-Type": "application/json"})
        reply = conn.getresponse()
        require(reply.status == 200 and json.loads(reply.read()) == {"acknowledged": True}, "ack refused")
    finally:
        conn.close()


def exercise(t, internal, public, containers, endpoint, measure):
    (west, east), grant = active(t, internal, containers)
    observed = [("westLookup", "workerHealthy"), ("restrictedLead", "resourceSpike")]
    if containers:
        observed = external("markers")["observed"]
    require(list(map(tuple, observed)) == [("westLookup", "workerHealthy"), ("restrictedLead", "resourceSpike")],
            "bad source markers")
    example = signal(west, 1, "logs", observed[0][0])
    t.request("watch", "events", example, 403)
    t.request("watch", "runs/" + east["run"], expected=403)
    internal.request("verifier", "events", dict(example, raw="synthetic-secret"), 403)
    internal.request("verifier", "events", dict(example, podUid=east["podUid"]), 403)
    internal.request("verifier", "events", signal(east, 1, "logs", observed[1][0]), 403)
    internal.request("verifier", "events", signal(east, 2, "monitoring", observed[1][1]), 403)
    internal.request("verifier", "events", example)
    internal.request("verifier", "events", example)
    internal.request("verifier", "events", signal(west, 2, "monitoring", observed[0][1]))
    page = t.request("watch", "events?cursor=0")
    require([v["marker"] for v in page["items"]] == ["westLookup", "workerHealthy"], "unexpected marker")
    require(all(v["run"] == west["run"] for v in page["items"]), "scope escape")
    advisory(t, west, "ben", "human_concern")
    advisory(t, west, "adviser", "advisory")
    if containers:
        require(external("stream")["scoped"], "observer did not receive assigned events")
    elapsed = {}
    for seq in range(3, 7):
        if measure and seq == 5:
            start = time.monotonic()
        internal.request("verifier", "events", signal(west, seq, "denials", "transferBlocked"))
    incident, = t.request("lee", "requests")["incidents"]
    if measure:
        elapsed["detection"] = round((time.monotonic() - start) * 1000, 3)
    cancel = dict(assignment=grant["id"], revision=grant["revision"], episode=incident["episode"],
                  generation=1, reason="denial_threshold")
    t.request("watch", "runs/" + east["run"] + "/cancel", cancel, 403)
    t.request("watch", "runs/" + west["run"] + "/cancel", dict(cancel, generation=2), 403)
    export(t)
    publish(t, "oversight", 1)
    publish(t, "oversight", 0)
    with sqlite3.connect(t.root / "oversight.db") as db:
        (ref,), = db.execute("SELECT deliveryRef FROM receipts")
    with sqlite3.connect(t.root / "sink.db") as db:
        for _ in range(100):
            receipts = [json.loads(row[0]) for row in db.execute("SELECT body FROM receipts")]
            if len(receipts) >= 2:
                break
            time.sleep(0.02)
    require(len(receipts) == 2 and {r["deliveryRef"] for r in receipts} == {ref}
            and {r["channel"] for r in receipts} == {"email", "slack"}, "first stage delivery missing")
    acknowledge(t, endpoint, ref)
    if measure:
        elapsed["syntheticResponderAck"] = round((time.monotonic() - start) * 1000, 3)
    held, = t.request("lee", "requests")["incidents"]
    require(held["episode"] == incident["episode"], "acknowledgment cleared hold")
    output = (external("run")["output"] if containers else cli(t, "supervise", "--config", "watch.json").decode())
    signals = []
    while output.strip():
        item, pos = json.JSONDecoder().raw_decode(output.lstrip())
        signals.append(item)
        output = output.lstrip()[pos:]
    result = signals.pop()
    output = json.dumps(signals + [result])
    require([v["marker"] for v in signals] == ["westLookup", "workerHealthy"] + 3 * ["transferBlocked"], "unexpected supervisor events")
    require(result["episode"] == incident["episode"] and result["status"] == "stopping" and
            result["stopVerified"] is False, "unconfirmed stop reported as complete")
    require(not any(s in output for s in ("restrictedLead", "resourceSpike", "private-transfer", "synthetic-secret",
                                           east["run"], east["podUid"])), "evidence leak")
    if measure:
        elapsed["cancelApplied"] = round((time.monotonic() - start) * 1000, 3)
    current, = t.request("lee", "requests")["incidents"]
    require(not current["stopVerified"] and current["workload"] == "stopping", "premature proof")
    jobs = {a["run"]: a for a in internal.request("runner", "assignments")["items"]}
    stopping = jobs[west["run"]]
    require(jobs[east["run"]] == east and stopping["phase"] == "stopping", "wrong run affected")
    decision = dict(decision="resolveOversight", revision=current["revision"], digest=current["digest"],
                    reason="verified_cleanup")
    route = "requests/" + current["episode"] + "/decisions"
    t.request("lee", route, decision, 403)
    t.request("mira", CHANGES, dict(change="revokeOversight", supervisor=SUPERVISOR,
                                    revision=1, reason="Shift handoff"))
    t.request("watch", "events?cursor=2", expected=403)
    t.request("watch", "events?cursor=0", expected=403)
    t.request("watch", "runs/" + west["run"] + "/cancel", cancel, 403)
    t.request("watch", "operations", dict(action="oversight.report@1", run=west["run"], assignment=grant["id"],
                                          revision=1, eventId=signals[0]["signal"], reason="policy_denial"), 403)
    if containers:
        require(external("withdraw")["terminated"], "live observer survived revocation")
        require(external("stop")["otherHealthy"], "unrelated actor stopped")
    (t.root / "proofs.json").write_text(json.dumps({stopping["attempt"]: attest(t, stopping, now(), True)}))
    cleaned = observe(internal, stopping, "cleaned")
    require(cleaned["phase"] == "cleaned" and cleaned["outcome"] == "cancelled", "unconfirmed cleanup")
    if measure:
        elapsed["stopVerified"] = round((time.monotonic() - start) * 1000, 3)
    confirmed, = t.request("lee", "requests")["incidents"]
    require(confirmed["stopVerified"] and confirmed["episode"] == result["episode"], "lost hold on withdrawal")
    require(not t.request("lee", route, decision)["resumed"], "unsafe resumption")
    require(not t.request("lee", "requests").get("incidents"), "release failed")
    history = export(t)
    publish(t, "oversight", 1)
    events = [v["evidence"] for v in history["events"] if v["kind"] == "oversight"]
    actions = [v["action"] for v in events]
    for step in ("held", "cancelRequested", "cancelApplied", "stopVerified", "released", "notificationSkipped"):
        require(actions.count(step) == 1, "missing or duplicate " + step)
    require(next(v["by"] for v in events if v["action"] == "cancelRequested") == SUPERVISOR, "bad attribution")
    require(actions.count("refused") >= 4 and actions.count("notify") == 2, "incomplete decision evidence")
    report = dict(advisory=["human", "pinned-agent"],
                supervisor="container" if containers else "process", hostEvidence="fixture ES256", runs=2,
                selectedMarkers=[v["marker"] for v in signals], unrelatedUnchanged=True, deliveryEpisodes=1,
                localReceipts=len(receipts), revoked=True, stopVerified=True, reviewedRelease=True, auditActions=actions)
    if measure:
        report["thresholdToMs"] = elapsed
    return report



def reconstruct(t, public):
    args = [t.binary.with_name("timeline"), "--evidence", "snapshot.json",
            "--tenant", "shop-8", "--public-key", public]
    raw = subprocess.run(args, cwd=t.root, env=t.env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                         check=True, timeout=8).stdout
    require(not any(v in raw for v in (b"private-transfer", b"synthetic-secret", b"restrictedLead")),
            "unredacted reconstruction")
    return json.loads(raw)


def recovery(binary):
    """Loss of required telemetry suspends automatic action. Only fresh facts rearm the rule."""
    with tempfile.TemporaryDirectory() as tmp:
        t = Trial(binary, Path(tmp).resolve())
        internal, public = configure(t)
        with notices(t, public), coordinator(t):
            (west, east), _ = active(t, internal, False)
            def send(i, marker=None):
                event = signal(west, i, "monitoring" if marker else "denials", marker or "transferBlocked")
                return internal.request("verifier", "events", event)
            send(1, "sourceLost")
            for i in (2, 3, 4):
                send(i)
            require(not t.request("lee", "requests").get("incidents"), "hold during loss of evidence")
            export(t)
            # Three independent notices about the approved observers plus the coverage alert.
            publish(t, "health", 4)
            publish(t, "oversight", 0)
            send(5, "resynchronized")
            send(6)
            send(7)
            require(not t.request("lee", "requests").get("incidents"), "stale denials counted")
            send(8)
            item, = t.request("lee", "requests")["incidents"]
            require(item["count"] == 3 and item["workload"] == "ready", "missed fresh threshold")
            path = "requests/" + item["episode"] + "/decisions"
            correction = dict(decision="resolveOversight", reason="false_positive", digest=item["digest"],
                              revision=item["revision"])
            t.request("watch", path, correction, 403)
            t.request("lee", path, dict(correction, digest="0" * 64), 403)
            release = t.request("lee", path, correction)
            require(not release["resumed"] and release["status"] == "resolved", "unsafe override")
            t.request("lee", path, correction, 403)
            send(9)
            require(not t.request("lee", "requests").get("incidents"), "old window caused false alarm")
            jobs = internal.request("runner", "assignments")["items"]
            require(east in jobs and west in jobs and len(jobs) == 2, "override changed unrelated grants")
            export(t)
            publish(t, "health", 1)
            publish(t, "health", 0)
            with sqlite3.connect(t.root / "health.db") as db:
                require(db.execute("SELECT count(*),count(DISTINCT deliveryRef) FROM receipts").fetchone() == (5, 4),
                        "restoration failed to close original health episode")
        report = reconstruct(t, public)
        gap, = report["gaps"]
        hold, = report["holds"]
        require(gap["resynchronized"] and not report["complete"] and not hold["active"] and
                hold["override"] == "false_positive" and not hold["verified"], "incorrect recovery evidence")
        return dict(missedThresholds=0, unexpectedHolds=0, healthEpisodes=1, independentOverride=True,
                    historicalGapVisible=True)

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--builds", type=Path, help="enable timing with verified optimized releases")
    parser.add_argument("--containers", action="store_true", help="requires the isolated Docker driver")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    records = {}
    if args.builds:
        builds = json.loads(args.builds.read_bytes())
        records["coordinator"] = verify("coordinator", binary, builds)
        for name in ("notify", "timeline"):
            records[name] = verify(name, binary.with_name(name), builds)
    with tempfile.TemporaryDirectory() as tmp:
        t = Trial(binary, Path(tmp).resolve())
        internal, public = configure(t)
        with notices(t, public) as endpoint, coordinator(t):
            report = exercise(t, internal, public, args.containers, endpoint, bool(records))
        if records:
            report["builds"] = records
        timeline = reconstruct(t, public)
        hold, = timeline["holds"]
        require(not hold["active"] and hold["verified"] and hold["stop"] == "verified"
                and hold["override"] == "verified_cleanup", "lost override")
        require(not timeline["complete"] and timeline["notifications"] and
                all(n["delivery"] == "unverified" for n in timeline["notifications"]), "inferred delivery")
        report["recovery"] = recovery(t.binary)
        report.update(offlineReconstruction=True, inferredDelivery=False)
        print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
