#!/usr/bin/env python3
"""Compare a stock HTTP server behind private ingress and native inventory.

Only private loopback fixtures, disposable credentials and synthetic data.
An accessible legacy backend is intentional and must block protection.
"""
import argparse
from contextlib import contextmanager
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from management import TENANT, Trial, require

IP = "127.0.0.1"


@contextmanager
def running(t, port, args):
    proc = subprocess.Popen(args, cwd=t.root, env=t.env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(120):
            require(proc.poll() is None, "service stopped during startup")
            try:
                with socket.create_connection((IP, port), timeout=0.25):
                    break
            except ConnectionRefusedError:
                time.sleep(0.05)
        else:
            raise RuntimeError("service failed to listen")
        yield
        require(proc.poll() is None, "service stopped during comparison")
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=5)


def read(port, ctx=None):
    conn = (http.client.HTTPSConnection(IP, port, timeout=2, context=ctx) if ctx
            else http.client.HTTPConnection(IP, port, timeout=2))
    try:
        conn.request("GET", "/status")
        res = conn.getresponse()
        return res.status, res.read(1024)
    finally:
        conn.close()


def legacy(t):
    public = t.root / "public"
    public.mkdir()
    content = b"stock is available"
    (public / "status").write_bytes(content)
    with socket.socket() as sock:
        sock.bind((IP, 0))
        backend = sock.getsockname()[1]
    events = []

    class Ingress(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            pin = hashlib.sha256(self.connection.getpeercert(binary_form=True)).hexdigest()
            allowed = self.path == "/status" and pin == t.pins["ana"]["sha256"]
            code, data = read(backend) if allowed else (403, b"")
            events.append({"access": allowed, "status": code})
            self.send_response(code)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.minimum_version = ssl.TLSVersion.TLSv1_3
    server.verify_mode = ssl.CERT_REQUIRED
    server.load_verify_locations(cafile=str(t.root / "ca.pem"))
    server.load_cert_chain(t.root / "server.pem", t.root / "server.key")
    command = [sys.executable, "-I", "-B", "-m", "http.server", str(backend),
               "--bind", IP, "--directory", str(public)]
    with running(t, backend, command), ThreadingHTTPServer((IP, 0), Ingress) as ingress:
        ingress.socket = server.wrap_socket(ingress.socket, server_side=True)
        worker = threading.Thread(target=ingress.serve_forever, daemon=True)
        worker.start()
        try:
            require(read(ingress.server_port, t.contexts["ana"]) == (200, content), "ingress failure")
            require(read(ingress.server_port, t.contexts["unassigned"]) == (403, b""), "wrong principal admitted")
            direct = read(backend)
            require(direct == (200, content) and len(events) == 2, "missing alternate-path control")
            return {"level": "unmodified", "evidence": events, "alternatePath": True, "objectDecision": None,
                    "receipt": None, "cost": None, "protectedRouteEnabled": False}
        finally:
            ingress.shutdown()
            worker.join()


def native(t):
    identities = []
    for i, subject in enumerate(("connector", "reconciliation"), 20):
        t.enroll(subject, "service", i)
        identities.append({"tenant": TENANT, "role": "connector", "subject": "service/" + subject,
                           "sha256": t.pins[subject]["sha256"]})
    tls = {k: t.transport[k] for k in ("listen", "serverCert", "serverKey", "clientCa", "allowedHosts")}
    tls.update(purpose="inventory", allowedOrigins=[], identities=identities)
    (t.root / "stock-tls.json").write_text(json.dumps(tls))
    (t.root / "stock.json").write_text(json.dumps({
        "tlsConfig": "stock-tls.json", "database": "stock.db", "tenant": TENANT, "connector": "service/connector",
        "reconciler": "service/reconciliation", "generation": 1}))
    cmd = [t.binary, "inventory", "--config", "stock.json"]
    order = {"tenant": TENANT, "providerAccount": "inventory/" + TENANT, "operationId": "single",
             "digest": "5" * 64, "order": "R-17", "revision": 6, "sku": "SKU-42", "warehouse": "West",
             "quantity": 2, "generation": 1}

    def send(method, body=order, status=200, who="connector"):
        return t.request(who, "inventory/" + method, body, expected=status)

    with running(t, t.port, cmd):
        send("deliver", who="ana", status=403)
        send("deliver", who="reconciliation", status=403)
        send("deliver", dict(order, tenant="other"), status=403)
        send("deliver", dict(order, revision=5), status=409)
        require(send("stock")["available"] == 3, "unexpected stock change on denial")
        receipt = send("deliver")
        require(receipt["quantity"] == 2 and receipt["micros"] == 42 and receipt["closed"] is False,
                "missing native receipt")
        require(send("deliver") == receipt and send("stock")["available"] == 1, "duplicate effect")
        send("deliver", dict(order, quantity=1), status=409)
    with running(t, t.port, cmd):
        require(send("lookup") == receipt and send("stock")["available"] == 1, "lost durable receipt")
        cursor = send("snapshot", {}, who="reconciliation")
        page = send("list", {"cursor": cursor}, who="reconciliation")
        require(page["receipts"] == [receipt], "recovery history mismatch")
        pending = dict(order, operationId="closed", quantity=1)
        closed = send("close", pending, who="reconciliation")
        require(closed["closed"] and closed["quantity"] == 0, "missing close tombstone")
        send("deliver", pending, status=409)
        require(send("stock")["available"] == 1, "closed operation was executed")
    return {"level": "native", "objectDecision": True, "duplicateEffects": 0, "receiptVerified": True,
            "syntheticMicros": receipt["micros"], "restartVerified": True, "closureVerified": True,
            "directActorWriteDenied": True, "deploymentEgressQualified": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    with tempfile.TemporaryDirectory() as folder:
        trial = Trial(str(parser.parse_args().binary.resolve(strict=True)), Path(folder))
        print(json.dumps({"unmodified": legacy(trial), "inventory": native(trial)}, sort_keys=True))
