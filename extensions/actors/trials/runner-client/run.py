#!/usr/bin/env python3
"""Compare two release clients against one pinned, loopback-only TLS fixture."""
import argparse
from collections import Counter
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import platform
import select
import ssl
import statistics
import subprocess
import sys
import tempfile
import threading
import time

JOBS = "/apis/batch/v1/namespaces/trial/jobs"
ACCOUNTS = "/api/v1/namespaces/trial/serviceaccounts"
PODS = "/api/v1/namespaces/trial/pods"
NAME = "agent-trial"
POD = "agent-trial-1"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def certificate(root):
    # The temporary issuer and leaf are never supplied by the host.
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True, timeout=10)

    (root / "ca.cnf").write_text("[req]\ndistinguished_name=dn\nx509_extensions=ca\n[dn]\n"
                                 "[ca]\nbasicConstraints=critical,CA:TRUE\n"
                                 "keyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n")
    openssl("req", "-config", "ca.cnf", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=trial")
    openssl("x509", "-in", "ca.pem", "-outform", "DER", "-out", "ca.der")
    openssl("req", "-config", "ca.cnf", "-new", "-newkey", "rsa:2048", "-nodes",
            "-keyout", "tls.key", "-out", "tls.csr", "-subj", "/CN=trial")
    (root / "leaf.cnf").write_text("basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\n"
                                   "keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n")
    openssl("x509", "-req", "-in", "tls.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-set_serial", "2",
            "-days", "1", "-extfile", "leaf.cnf", "-out", "tls.pem")
    require(ssl.HAS_TLSv1_3, "use a Python build with TLS 1.3 support")
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(root / "tls.pem", root / "tls.key")
    return ctx


def trace(mode, state):
    # Independent wire expectations. The dropped POST is durable in this
    # script, so a newly started client must recover the same suspended Job.
    job_path, sa_path, pod_path = (JOBS + "/" + NAME, ACCOUNTS + "/" + NAME, PODS + "/" + POD)
    spec = {"serviceAccountName": NAME, "automountServiceAccountToken": False, "restartPolicy": "Never",
            "containers": [{"name": "agent", "image": "trial.invalid/worker@sha256:" + "a" * 64}]}
    job = {"apiVersion": "batch/v1", "kind": "Job", "metadata": {"name": NAME},
           "spec": {"suspend": True, "parallelism": 1, "backoffLimit": 0, "template": {"spec": spec}}}
    saved = dict(job, metadata={"name": NAME, "uid": "job-1", "resourceVersion": "2"})
    if mode == "lost":
        yield "POST", JOBS, job, 0, saved
        return
    if mode == "recover":
        require(state["job"] == saved, "restart did not recover the original Job")
        yield "GET", job_path, None, 200, state.pop("job")
    else:
        yield "POST", JOBS, job, 201, saved
    owners = [{"kind": "Job", "apiVersion": "batch/v1", "name": NAME, "uid": "job-1"}]
    account = {"apiVersion": "v1", "kind": "ServiceAccount", "automountServiceAccountToken": False,
               "metadata": {"name": NAME, "ownerReferences": owners}}
    registered = dict(account, metadata=dict(account["metadata"], uid="sa-1", resourceVersion="3"))
    yield "POST", ACCOUNTS, account, 201, registered
    if mode == "replace":
        yield "GET", job_path, None, 200, dict(saved, metadata=dict(saved["metadata"], uid="replacement"))
        return
    yield "GET", job_path, None, 200, saved
    yield "GET", sa_path, None, 200, registered
    patch = [{"op": "test", "path": "/metadata/uid", "value": "job-1"},
             {"op": "test", "path": "/metadata/resourceVersion", "value": "2"},
             {"op": "test", "path": "/spec/suspend", "value": True},
             {"op": "test", "path": "/spec/template", "value": {"spec": spec}},
             {"op": "replace", "path": "/spec/suspend", "value": False}]
    active = dict(saved, spec=dict(job["spec"], suspend=False), metadata=dict(saved["metadata"], resourceVersion="4"))
    yield "PATCH", job_path, patch, 200, active
    pod = {"metadata": {"name": POD, "uid": "pod-1", "ownerReferences": owners, "resourceVersion": "5"},
           "status": {"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]}}
    scope = PODS + "?fieldSelector=metadata.name%3D" + POD + "&limit=1"
    versioned = scope + "&resourceVersion=1"
    if mode == "recover":
        yield "GET", versioned, None, 410, {"reason": "Expired"}
    yield "GET", scope if mode == "recover" else versioned, None, 200, {"items": [pod]}
    if mode == "recover":
        yield "GET", pod_path, None, 200, dict(pod, metadata=dict(pod["metadata"], resourceVersion="1"))
    yield "GET", pod_path, None, 200, pod
    yield "GET", job_path, None, 200, active
    if mode == "swap":
        replaced = dict(registered, metadata=dict(registered["metadata"], uid="replacement"))
        yield "GET", sa_path, None, 200, replaced
        return
    yield "GET", sa_path, None, 200, registered
    for path, uid, version in ((sa_path, "sa-1", "3"), (job_path, "job-1", "4")):
        delete = {"kind": "DeleteOptions", "apiVersion": "v1", "propagationPolicy": "Background",
                  "preconditions": {"uid": uid, "resourceVersion": version}}
        yield "DELETE", path, delete, 200, {"status": "Success"}
    yield "GET", job_path, None, 404, {"reason": "NotFound"}
    if mode == "recover":
        yield "GET", pod_path, None, 403, {"reason": "Forbidden"}
        yield "GET", pod_path, None, 200, {"text": "a" * (4 * 1024 * 1024)}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True

    def setup(self):
        super().setup()
        self.server.connections += 1

    def log_message(self, *args):
        pass

    def respond(self):
        peer = self.server
        try:
            require(peer.pending, "unexpected retry or extra call")
            method, path, body, code, data = peer.pending.pop(0)
            require((self.command, self.path) == (method, path), "unexpected action or scope")
            require(self.headers["Authorization"] == "Bearer trial-only", "unrecognised credential")
            mime = "application/json-patch+json" if method == "PATCH" else "application/json"
            require(self.headers["Content-Type"] == mime, "wrong content type")
            n = int(self.headers.get("Content-Length", "0"))
            require(0 <= n < 8192 and not self.headers.get("Transfer-Encoding"), "unexpected request size")
            require((json.loads(self.rfile.read(n)) if n else None) == body, "unexpected request body")
            peer.counts[method] += 1
            if not code:
                peer.state["job"] = data
                self.close_connection = True
                return
            response = json.dumps(data).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except Exception as exc:
            peer.errors.append(str(exc))
            self.close_connection = True

    do_GET = do_POST = do_PATCH = do_DELETE = respond


def sample(pid):
    if sys.platform == "linux":
        proc = Path("/proc") / str(pid)
        stat = (proc / "stat").read_text().rsplit(")", 1)[1].split()
        mem = {line.split()[0]: int(line.split()[1]) for line in (proc / "smaps_rollup").read_text().splitlines()
               if line.startswith(("Rss:", "Pss:"))}
        return mem["Rss:"], mem["Pss:"], (int(stat[11]) + int(stat[12])) / os.sysconf("SC_CLK_TCK")
    if sys.platform == "darwin":
        rss, cpu = subprocess.check_output(["ps", "-p", str(pid), "-o", "rss=,time="], text=True).split()
        minutes, seconds = cpu.split(":")
        return int(rss), None, int(minutes) * 60 + float(seconds)
    raise RuntimeError("requires Linux or Darwin process accounting")


def idle(pid, seconds):
    start = time.monotonic()
    frames = []
    for tick in range(seconds + 1):
        time.sleep(max(0, start + tick - time.monotonic()))
        frames.append(sample(pid))
        require(time.monotonic() - start - tick < 1, "missed idle sample")
    duration = time.monotonic() - start
    rss, pss, cpu = zip(*frames)
    require(min(rss) > 0 and list(cpu) == sorted(cpu), "bad process counters")
    return {"seconds": duration, "samples": len(frames), "medianRssKiB": statistics.median(rss),
            "medianPssKiB": None if pss[0] is None else statistics.median(pss),
            "peakPssKiB": None if pss[0] is None else max(pss),
            "cpuSeconds": cpu[-1] - cpu[0], "corePercent": 100 * (cpu[-1] - cpu[0]) / duration}


def exercise(root, peer, binary, name, mode, seconds):
    peer.pending = list(trace(mode, peer.state))
    peer.counts, peer.connections = Counter(), 0
    with subprocess.Popen([binary, str(peer.server_port), root / "ca.der", mode], cwd=root,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          env={"HOME": str(root), "PATH": os.environ["PATH"]}) as p:
        try:
            require(select.select([p.stdout], [], [], 15)[0], "client exceeded time bound")
            line = p.stdout.readline()
            require(not peer.errors, str(peer.errors))
            require(line and not peer.pending, f"incomplete {name} {mode} trace")
            result = json.loads(line)
            require(result["release"] and result["client"] == name and result["mode"] == mode,
                    "wrong binary, mode or profile")
            require((result["readyUs"] is not None) == (mode in ("normal", "recover", "swap")),
                    "unsafe readiness")
            metrics = idle(p.pid, seconds) if seconds else None
            p.communicate(b"stop\n", timeout=10)
            require(p.returncode == 0, "client failed to shut down")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait()
    require(not peer.errors and not peer.pending, "unexpected request during idle")
    return {"mode": mode, "readyUs": result["readyUs"], "requests": sum(peer.counts.values()),
            "methods": dict(peer.counts), "tlsConnections": peer.connections}, metrics


def trial(root, tls, binary, name, seconds):
    pin, runs = digest(binary), []
    with HTTPServer(("127.0.0.1", 0), Handler) as peer:
        peer.socket = tls.wrap_socket(peer.socket, server_side=True)
        peer.state, peer.errors = {}, []
        thread = threading.Thread(target=peer.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        try:
            for mode in ["normal", "normal", "normal", "lost", "recover", "replace", "swap"]:
                result, metrics = exercise(root, peer, binary, name, mode, seconds if len(runs) == 2 else 0)
                if metrics:
                    warm = metrics
                runs.append(result)
            require(not peer.state and not peer.errors, "unfinished recovery")
        finally:
            peer.shutdown()
            thread.join()
    require(digest(binary) == pin, "binary changed")
    return {"bytes": binary.stat().st_size, "sha256": pin, "idle": warm,
            "normalMedianReadyUs": statistics.median(v["readyUs"] for v in runs[:3]), "runs": runs}


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("examples", type=Path)
    args.add_argument("--idle-seconds", type=int, default=60)
    opts = args.parse_args()
    require(1 <= opts.idle_seconds <= 600, "idle time must be between 1 and 600 seconds")
    clients = {}
    with tempfile.TemporaryDirectory(prefix="runner-clients-") as folder:
        root = Path(folder)
        tls = certificate(root)
        for name in ("kube", "hyper"):
            binary = (opts.examples / ("runner-" + name)).resolve(strict=True)
            clients[name] = trial(root, tls, binary, name, opts.idle_seconds)
    print(json.dumps({"scope": "isolated transport trace, synthetic Kubernetes API", "os": platform.system(),
                      "machine": platform.machine(), "kernel": platform.release(), "python": platform.python_version(),
                      "tlsServer": ssl.OPENSSL_VERSION, "clients": clients}, indent=2))


if __name__ == "__main__":
    main()
