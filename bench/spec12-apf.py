#!/usr/bin/env python3
"""Measure APF list/watch contention on one disposable cluster."""
import argparse
import base64
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import math
from pathlib import Path
import re
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit


APF = "/apis/flowcontrol.apiserver.k8s.io/v1"
CONTROLLER = "system:kube-controller-manager"
REFERENCE = "v1.33.13"
NAMESPACE = "apf-bench"


class TLSConnection(http.client.HTTPSConnection):
    def __init__(self, endpoint, context, tls_name):
        super().__init__(endpoint.hostname, endpoint.port, timeout=20, context=context)
        self.context = context
        self.tls_name = tls_name

    def connect(self):
        http.client.HTTPConnection.connect(self)
        self.sock = self.context.wrap_socket(self.sock, server_hostname=self.tls_name)


class API:
    def __init__(self, kubeconfig, cert_dir):
        config = json.loads(subprocess.check_output([
            "kubectl", "--kubeconfig", kubeconfig, "config", "view", "--raw", "--flatten", "--minify", "-o", "json",
        ]))
        cluster = config["clusters"][0]["cluster"]
        credentials = config["users"][0]["user"]
        self.endpoint = urlsplit(cluster["server"])
        if self.endpoint.scheme not in ("http", "https") or self.endpoint.path.strip("/"):
            raise ValueError("the fixture requires an HTTP(S) API server at the root URL")
        self.tls_name = cluster.get("tls-server-name", self.endpoint.hostname)
        self.context = ssl.create_default_context()
        if cluster.get("insecure-skip-tls-verify"):
            self.context.check_hostname = False
            self.context.verify_mode = ssl.CERT_NONE
        if "certificate-authority-data" in cluster:
            ca = base64.b64decode(cluster["certificate-authority-data"]).decode()
            self.context.load_verify_locations(cadata=ca)
        if "client-certificate-data" in credentials:
            cert = cert_dir / "cert"
            key = cert_dir / "key"
            cert.write_bytes(base64.b64decode(credentials["client-certificate-data"]))
            key.write_bytes(base64.b64decode(credentials["client-key-data"]))
            self.context.load_cert_chain(cert, key)
        self.token = credentials.get("token")
        if not self.token and "client-certificate-data" not in credentials:
            raise ValueError("the fixture requires an inline client certificate or token")

    def request(self, method, path, body=None, actor=None, watch=False):
        connection = (
            TLSConnection(self.endpoint, self.context, self.tls_name)
            if self.endpoint.scheme == "https"
            else http.client.HTTPConnection(self.endpoint.hostname, self.endpoint.port, timeout=20)
        )
        content_type = "application/merge-patch+json" if method == "PATCH" else "application/json"
        headers = {"Content-Type": content_type, "Accept": "application/json"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        if actor:
            headers["Impersonate-User"] = actor
        try:
            connection.request(method, path, None if body is None else json.dumps(body), headers)
            response = connection.getresponse()
            if watch and response.status == 200:
                for line in response:
                    event = json.loads(line)
                    if event["type"] == "ERROR":
                        return event["object"].get("code", 500), b""
                    annotations = event["object"].get("metadata", {}).get("annotations", {})
                    if annotations.get("k8s.io/initial-events-end") == "true":
                        return 200, b""
                return "missing-bookmark", b""
            return response.status, response.read()
        finally:
            connection.close()

    def checked(self, method, path, body=None):
        status, raw = self.request(method, path, body)
        if status not in (200, 201, 202):
            raise RuntimeError(f"{method} {path}: {status} {raw[:512]!r}")
        return json.loads(raw)


def create(api, path, name, **fields):
    return api.checked("POST", path, {"metadata": {"name": name}, **fields})


def setup(api, namespace, args):
    root = f"/api/v1/namespaces/{namespace}"
    role_base = f"/apis/rbac.authorization.k8s.io/v1/namespaces/{namespace}"
    lease_base = f"/apis/coordination.k8s.io/v1/namespaces/{namespace}/leases"
    noise, peer = f"{namespace}-hot", f"{namespace}-peer"

    create(api, role_base + "/roles", "apf-bench", rules=[
        {"apiGroups": [""], "resources": ["configmaps"], "verbs": ["get", "list", "watch", "patch"]},
        {"apiGroups": ["coordination.k8s.io"], "resources": ["leases"], "verbs": ["get", "update"]},
    ])
    create(api, role_base + "/rolebindings", "apf-bench", roleRef={
        "apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "apf-bench"
    }, subjects=[
        {"apiGroup": "rbac.authorization.k8s.io", "kind": "User", "name": name}
        for name in (noise, peer, CONTROLLER)
    ])
    create(api, APF + "/prioritylevelconfigurations", namespace, spec={
        "type": "Limited", "limited": {
            "nominalConcurrencyShares": args.shares, "lendablePercent": 0, "borrowingLimitPercent": 0,
            "limitResponse": {"type": "Queue", "queuing": {"queues": 32, "handSize": 3, "queueLengthLimit": 4}},
        },
    })
    create(api, APF + "/flowschemas", namespace, spec={
        "matchingPrecedence": 50, "priorityLevelConfiguration": {"name": namespace},
        "distinguisherMethod": {"type": "ByUser"},
        "rules": [{
            "subjects": [{"kind": "User", "user": {"name": name}} for name in (noise, peer)],
            "resourceRules": [{"apiGroups": [""], "verbs": ["list", "watch"],
                               "resources": ["configmaps"], "namespaces": [namespace]}],
        }],
    })
    for i in range(args.objects):
        create(api, root + "/configmaps", f"object-{i:05d}", data={"payload": "x" * args.payload_bytes})
    create(api, lease_base, "apf-bench", spec={"holderIdentity": CONTROLLER, "leaseDurationSeconds": 5})
    return root + "/configmaps", lease_base + "/apf-bench", noise, peer


def metrics(api, level):
    status, data = api.request("GET", "/metrics")
    if status != 200:
        raise RuntimeError(f"GET /metrics returned {status}")
    result = {}
    gauges = {
        "litek8s_apf_queued_requests": "queued",
        "apiserver_flowcontrol_current_inqueue_requests": "queued",
        "litek8s_apf_executing_requests": "executing",
        "apiserver_flowcontrol_current_executing_requests": "executing",
        "litek8s_apf_nominal_seats": "nominal_seats",
        "apiserver_flowcontrol_nominal_limit_seats": "nominal_seats",
        "litek8s_apf_queue_entry_bytes": "queue_entry_bytes",
    }
    for line in data.decode().splitlines():
        if line.startswith(("process_resident_memory_bytes ", "litek8s_process_resident_bytes ")):
            result["process_rss_bytes"] = float(line.split()[1])
        if f'priority_level="{level}"' not in line:
            continue
        match = re.match(r"([_a-zA-Z][_a-zA-Z0-9]*)\{[^}]*\}\s+(\S+)", line)
        if match and match[1] in gauges:
            key = gauges[match[1]]
            result[key] = result.get(key, 0) + float(match[2])
    return result


def p99(samples):
    return round(sorted(samples)[math.ceil(0.99 * len(samples)) - 1] * 1000, 3) if samples else None


def run(api, namespace, args):
    path, lease_path, noise, peer = setup(api, namespace, args)
    watch_path = path + "?watch=true&resourceVersion=0&resourceVersionMatch=NotOlderThan&sendInitialEvents=true&allowWatchBookmarks=true&timeoutSeconds=15"
    idle = metrics(api, namespace)
    # Upstream digests changes asynchronously. Start both profiles once
    # the level is reflected in the server's admission metrics.
    if args.target != "base":
        deadline = time.monotonic() + 15
        while not idle.get("nominal_seats"):
            if time.monotonic() >= deadline:
                raise RuntimeError("the API server did not activate the fixture priority level")
            time.sleep(0.25)
            idle = metrics(api, namespace)
    stop = threading.Event()
    records = defaultdict(list)
    lease_successes = []
    scrapes = []
    lease = api.checked("GET", lease_path)

    def request(method, url, body=None, actor=None, watch=False):
        try:
            return api.request(method, url, body, actor, watch)
        except (OSError, http.client.HTTPException) as err:
            return type(err).__name__, b""

    def loop(label, invoke, interval=0):
        # One samples list per worker, merged once to avoid a global lock
        # on the measurement path. The api worker count bounds concurrency.
        samples = []
        while not stop.is_set():
            started = time.monotonic()
            code = invoke()
            elapsed = time.monotonic() - started
            samples.append((code, elapsed))
            if interval:
                stop.wait(max(0, interval - elapsed))
        return label, samples

    def renew():
        lease["spec"]["renewTime"] = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime()) + ".%06dZ" % (time.time_ns() // 1000 % 1_000_000)
        status, raw = request("PUT", lease_path, lease, CONTROLLER)
        if status == 200:
            lease.update(json.loads(raw))
            lease_successes.append(time.monotonic())
        return status

    def write():
        return request("PATCH", path + "/object-00000", {"data": {"timestamp": str(time.time_ns())}}, CONTROLLER)[0]

    def scrape():
        scrapes.append(metrics(api, namespace))
        return 200

    with ThreadPoolExecutor(max_workers=args.lists + args.watches + 4) as pool:
        workers = []
        for count, label, call, interval in [
            (args.lists, "hot_list", lambda: request("GET", path, actor=noise)[0], 0),
            (args.watches, "hot_watch_init", lambda: request("GET", watch_path, actor=noise, watch=True)[0], 0),
            (1, "peer_list", lambda: request("GET", path, actor=peer)[0], 0.25),
            (1, "lease_renewal", renew, 0.25),
            (1, "controller_write", write, 0.25),
            (1, "scrape", scrape, 0.25),
        ]:
            workers.extend(pool.submit(loop, label, call, interval) for _ in range(count))
        started = time.monotonic()
        try:
            time.sleep(args.seconds)
        finally:
            stop.set()
        finished = time.monotonic()
        for worker in workers:
            label, samples = worker.result()
            if label != "scrape":
                records[label].extend(samples)
    summary = {}
    for label, samples in sorted(records.items()):
        successes = [elapsed for code, elapsed in samples if code == 200]
        summary[label] = {
            "statuses": dict(Counter(str(code) for code, _ in samples)),
            "success_per_second": round(len(successes) / (finished - started), 3),
            "p99_ms": p99([elapsed for _, elapsed in samples]),
            "success_p99_ms": p99(successes),
        }
    lease_ticks = [started, *[tick for tick in lease_successes if started <= tick <= finished], finished]
    peak = {key: max(sample[key] for sample in scrapes if key in sample) for key in set().union(*scrapes)}
    return {
        "target": args.target, "duration_s": args.seconds, "objects": args.objects, "payload_bytes": args.payload_bytes,
        "list_workers": args.lists, "watch_workers": args.watches, "shares": args.shares,
        "metrics_idle": idle, "metrics_peak": peak, "requests": summary,
        "max_lease_success_gap_ms": round(max(b - a for a, b in zip(lease_ticks, lease_ticks[1:])) * 1000, 3),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True)
    parser.add_argument("--target", choices=("litek8s", "upstream", "base"), required=True)
    parser.add_argument("--seconds", default=30, type=int)
    parser.add_argument("--objects", default=256, type=int)
    parser.add_argument("--payload-bytes", default=8192, type=int)
    parser.add_argument("--lists", default=24, type=int)
    parser.add_argument("--watches", default=12, type=int)
    parser.add_argument("--shares", default=1, type=int)
    args = parser.parse_args()
    if min(args.seconds, args.objects, args.payload_bytes, args.lists, args.watches, args.shares) <= 0:
        parser.error("duration, object count, payload, worker counts and shares must be positive")

    with tempfile.TemporaryDirectory(prefix="litek8s-apf-") as directory:
        api = API(args.kubeconfig, Path(directory))
        version = api.checked("GET", "/version")["gitVersion"]
        if args.target == "upstream" and version != REFERENCE:
            parser.error(f"expected Kubernetes {REFERENCE}, got {version}")
        if args.target != "upstream" and "+litek8s" not in version:
            parser.error(f"expected a litek8s API server, got {version}")
        # Stable names give the hot and peer flows disjoint, identical
        # shuffle-sharding hands on every trial.
        artifacts = (
            f"{APF}/flowschemas/{NAMESPACE}", f"{APF}/prioritylevelconfigurations/{NAMESPACE}",
            f"/api/v1/namespaces/{NAMESPACE}",
        )
        for path in artifacts:
            status, _ = api.request("GET", path)
            if status != 404:
                parser.error(f"{path} must be absent before the trial (HTTP {status})")
        create(api, "/api/v1/namespaces", NAMESPACE)
        try:
            result = run(api, NAMESPACE, args)
        finally:
            for path in artifacts:
                try:
                    status, data = api.request("DELETE", path)
                    if status not in (200, 202, 404):
                        print(f"cleanup {path}: {status} {data[:512]!r}", file=sys.stderr)
                except OSError as err:
                    print(f"cleanup {path}: {err}", file=sys.stderr)
            deadline = time.monotonic() + 30
            for path in artifacts:
                while time.monotonic() < deadline:
                    status, _ = api.request("GET", path)
                    if status == 404:
                        break
                    time.sleep(0.25)
                else:
                    print(f"cleanup {path}: still present after 30 seconds", file=sys.stderr)
        result["server_version"] = version
        print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
