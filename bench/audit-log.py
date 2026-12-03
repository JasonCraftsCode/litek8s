#!/usr/bin/env python3
"""Paired localhost Secret-write latency and audit log volume, without a VM."""

import argparse
import http.client
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time


SECRET_PATH = "/api/v1/namespaces/default/secrets"
SECRET_VALUE = "synthetic-audit-fixture-value"
TOKEN = "local-audit-benchmark-token"
POLICY = """apiVersion: audit.k8s.io/v1
kind: Policy
rules:
- level: Metadata
  resources: [{group: "", resources: [secrets]}]
"""


def request(connection, method, path, body=None, headers=None):
    connection.request(method, path, body=body, headers=headers or {})
    response = connection.getresponse()
    return response.status, response.getheader("Audit-ID"), response.read()


def wait_for_api(process, kubeconfig):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline and process.poll() is None:
        if kubeconfig.exists():
            match = re.search(r"(?m)^\s+server: https?://127\.0\.0\.1:(\d+)\s*$", kubeconfig.read_text())
            if match:
                connection = http.client.HTTPConnection("127.0.0.1", int(match[1]), timeout=3)
                try:
                    if request(connection, "GET", "/version")[0] == 200:
                        return connection
                except OSError:
                    pass
                connection.close()
        time.sleep(0.02)
    raise RuntimeError("API server did not become ready")


def audit_files(log):
    return sorted(log.parent.glob("audit-*.jsonl")) + [log]


def verify(log, ids):
    raw = b"".join(path.read_bytes() for path in audit_files(log))
    expected = set(ids)
    received = set()
    completed = set()
    for line in raw.splitlines():
        event = json.loads(line)
        audit_id = event["auditID"]
        if (
            event["apiVersion"] != "audit.k8s.io/v1"
            or event["level"] != "Metadata"
            or event["user"]["username"] != "audit-bench"
            or event["objectRef"]["resource"] != "secrets"
            or event["verb"] != "create"
            or "requestObject" in event
            or "responseObject" in event
        ):
            raise ValueError(f"unexpected audit event {audit_id}")
        if event["stage"] == "RequestReceived":
            if audit_id in received:
                raise ValueError(f"duplicate receipt for {audit_id}")
            received.add(audit_id)
        elif event["stage"] == "ResponseComplete":
            if (
                audit_id not in received or audit_id in completed
                or event["responseStatus"]["code"] != 201 or not event["objectRef"]["name"]
            ):
                raise ValueError(f"unexpected completion for {audit_id}")
            completed.add(audit_id)
        else:
            raise ValueError(f"unexpected stage for {audit_id}")
    if received != expected or completed != expected or SECRET_VALUE.encode() in raw or TOKEN.encode() in raw:
        raise ValueError("audit log volume, audit IDs, or Secret redaction did not match")
    return len(raw)


def quantile(samples, fraction):
    return sorted(samples)[math.ceil(len(samples) * fraction) - 1]


def run(binary, mode, writes, warmup, persistent, rotate_mib):
    with tempfile.TemporaryDirectory(prefix="litek8s-audit-") as tmp:
        root = Path(tmp)
        log = root / "audit.jsonl"
        (root / "policy.yaml").write_text(POLICY)
        tokens = root / "tokens.csv"
        tokens.write_text(f"{TOKEN},audit-bench,audit-bench,system:masters\n")
        tokens.chmod(0o600)
        cmd = [
            str(binary), "apiserver", "--listen", "127.0.0.1:0", "--no-node", "--no-cluster-dns",
            "--in-cluster-port", "0", "--no-wireguard", "--disable-loadbalancer-ports",
            "--kubeconfig", str(root / "kubeconfig"), "--token-auth-file", str(tokens),
        ]
        if persistent:
            cmd += ["--data-dir", str(root / "data")]
        if mode == "metadata":
            cmd += ["--audit-policy-file", str(root / "policy.yaml"), "--audit-log-path", str(log)]
            if rotate_mib:
                cmd += ["--audit-log-maxsize", str(rotate_mib)]
        env = dict(os.environ, LITEK8S_HOME=str(root / "home"))
        with (root / "server.log").open("wb") as server_log:
            started = time.perf_counter_ns()
            process = subprocess.Popen(cmd, env=env, stdout=server_log, stderr=server_log)
            connection = None
            try:
                connection = wait_for_api(process, root / "kubeconfig")
                ready_ms = (time.perf_counter_ns() - started) / 1e6
                ids = []
                latency_ms = []
                before = 0
                for index in range(writes + warmup):
                    if index == warmup and mode == "metadata":
                        before = sum(path.stat().st_size for path in audit_files(log))
                    payload = json.dumps({
                        "apiVersion": "v1", "kind": "Secret", "metadata": {"name": f"audit-bench-{index}"},
                        "stringData": {"sample": SECRET_VALUE},
                    })
                    headers = {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"}
                    start = time.perf_counter_ns()
                    status, audit_id, body = request(connection, "POST", SECRET_PATH, payload, headers)
                    elapsed_ms = (time.perf_counter_ns() - start) / 1e6
                    if status != 201:
                        raise RuntimeError(f"Secret write returned {status}: {body!r}")
                    if mode == "metadata":
                        if not audit_id:
                            raise RuntimeError("audited write did not return Audit-ID")
                        ids.append(audit_id)
                    elif audit_id:
                        raise RuntimeError("disabled audit returned Audit-ID")
                    if index >= warmup:
                        latency_ms.append(elapsed_ms)
                byte_count = verify(log, ids) - before if mode == "metadata" else 0
            except Exception as error:
                process.terminate()
                process.wait(timeout=5)
                raise RuntimeError((root / "server.log").read_text()) from error
            finally:
                if connection:
                    connection.close()
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
        return {
            "ready_ms": ready_ms,
            "writes_per_second": writes * 1000 / sum(latency_ms),
            "p50_ms": statistics.median(latency_ms),
            "p95_ms": quantile(latency_ms, 0.95),
            "p99_ms": quantile(latency_ms, 0.99),
            "log_bytes": byte_count,
            "log_bytes_per_write": byte_count / writes,
            "rotations": len(audit_files(log)) - 1,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--base", type=Path, help="Also measure an unmodified litek8s binary with auditing disabled")
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--writes", type=int, default=1000)
    parser.add_argument("--warmup", type=int, default=100)
    parser.add_argument("--in-memory", action="store_true", help="Run without the usual object WAL")
    parser.add_argument("--rotate-mib", type=int, default=0, help="Rotate at this size in MiB (0 uses the default)")
    args = parser.parse_args()
    if args.pairs < 1 or args.writes < 1 or args.warmup < 0 or args.writes + args.warmup > 30000:
        parser.error("require positive pairs and writes, nonnegative warmup, and at most 30000 total writes per run")
    if args.rotate_mib < 0:
        parser.error("require a nonnegative rotation size")

    binary = args.binary.resolve(strict=True)
    modes = {"off": (binary, "off"), "metadata": (binary, "metadata")}
    if args.base:
        modes["base"] = (args.base.resolve(strict=True), "off")
    trials = {name: [] for name in modes}
    for pair in range(args.pairs):
        order = list(modes) if pair % 2 == 0 else reversed(modes)
        for name in order:
            path, mode = modes[name]
            trials[name].append(run(path, mode, args.writes, args.warmup, not args.in_memory, args.rotate_mib))
    median = {
        mode: {key: statistics.median(trial[key] for trial in rows) for key in rows[0]}
        for mode, rows in trials.items()
    }
    print(json.dumps({
        "writes": args.writes, "warmup": args.warmup, "wal": not args.in_memory, "rotate_mib": args.rotate_mib,
        "binaries": {name: subprocess.check_output([str(path), "--version"], text=True).strip()
                     for name, (path, _) in modes.items()},
        "median": median, "trials": trials,
    }, indent=2))


if __name__ == "__main__":
    main()
