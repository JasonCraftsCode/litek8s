#!/usr/bin/env python3
"""Measure plain, topology, and affinity scheduling on an isolated Linux API server."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import socket
import statistics
import subprocess
import tempfile
import threading
import time


CPU_TICKS = os.sysconf("SC_CLK_TCK")
ZONE = "topology.kubernetes.io/zone"
PODS = "/api/v1/namespaces/default/pods"
PROBES = PODS + "?labelSelector=bench%3Dprobe"
WATCH_TIMEOUT = 240
CONTAINER = {"name": "pause", "image": "registry.k8s.io/pause:3.10",
             "resources": {"requests": {"cpu": "10m", "memory": "8Mi"}}}


def request(client, method, path, body=None, content_type="application/json"):
    client.request(method, path, body=json.dumps(body) if body is not None else None,
                   headers={"Content-Type": content_type})
    response = client.getresponse()
    data = response.read()
    if response.status >= 300:
        raise RuntimeError(f"{method} {path}: {response.status} {data.decode()}")
    if response.getheader("Content-Type", "").startswith("application/json") and data:
        return json.loads(data)
    return data


def pod(name, spec, labels):
    return {"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "labels": labels},
            "spec": {"containers": [CONTAINER], **spec}}


def create_rows(port, rows, parallelism):
    def create_chunk(chunk):
        client = HTTPConnection("127.0.0.1", port, timeout=30)
        try:
            for path, resource, before in chunk:
                if before is not None:
                    before[resource["metadata"]["name"]] = time.monotonic_ns()
                request(client, "POST", path, resource)
        finally:
            client.close()

    with ThreadPoolExecutor(max_workers=parallelism) as pool:
        list(pool.map(create_chunk, (rows[i::parallelism] for i in range(parallelism))))


def seed(client, port, node_count, peers, parallelism):
    names = [f"node-{i:03}" for i in range(node_count)]
    for i, name in enumerate(names):
        request(client, "POST", "/api/v1/nodes",
                {"apiVersion": "v1", "kind": "Node",
                 "metadata": {"name": name, "labels": {ZONE: f"zone-{i % 3}"}}})
        resources = {"cpu": "128", "memory": "256Gi", "pods": "1000"}
        request(client, "PATCH", f"/api/v1/nodes/{name}/status",
                {"status": {"capacity": resources, "allocatable": resources,
                            "conditions": [{"type": "Ready", "status": "True"}]}},
                "application/merge-patch+json")
    create_rows(port, [
        (PODS, pod(f"anchor-{i:05}", {"nodeName": names[i % node_count]}, {"group": "anchor"}), None)
        for i in range(peers)
    ], parallelism)


def probe_spec(workload):
    selector = {"matchLabels": {"group": "anchor"}}
    if workload == "plain":
        return {}
    if workload in ("hard-spread", "soft-spread"):
        return {"topologySpreadConstraints": [{
            "maxSkew": 1, "topologyKey": ZONE, "labelSelector": selector,
            "whenUnsatisfiable": "DoNotSchedule" if workload == "hard-spread" else "ScheduleAnyway",
        }]}
    term = {"topologyKey": ZONE, "labelSelector": selector}
    return {"affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [term]},
                         "podAntiAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [
                             {"weight": 100, "podAffinityTerm": term}
                         ]}}}


def cpu_seconds(proc):
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / CPU_TICKS


def pss_kib(proc):
    return next(int(line.split()[1]) for line in (proc / "smaps_rollup").read_text().splitlines()
                if line.startswith("Pss:"))


def measure(client, port, pid, workload, probes, parallelism):
    rv = request(client, "GET", PROBES)["metadata"]["resourceVersion"]
    before, bound = {}, {}
    proc = Path("/proc") / str(pid)
    peak = [pss_kib(proc)]
    done = threading.Event()

    def sample():
        while not done.wait(0.025):
            peak[0] = max(peak[0], pss_kib(proc))

    def watch():
        watcher = HTTPConnection("127.0.0.1", port, timeout=WATCH_TIMEOUT + 10)
        try:
            watcher.request("GET", f"{PROBES}&watch=true&resourceVersion={rv}&timeoutSeconds={WATCH_TIMEOUT}")
            response = watcher.getresponse()
            if response.status != 200:
                raise RuntimeError(f"watch failed with HTTP {response.status}: {response.read()!r}")
            for line in response:
                event = json.loads(line)
                resource = event["object"]
                if event["type"] == "ERROR":
                    raise RuntimeError(f"watch error: {resource}")
                if resource.get("spec", {}).get("nodeName"):
                    bound.setdefault(resource["metadata"]["name"], time.monotonic_ns())
                    if len(bound) == probes:
                        return
            raise RuntimeError(f"watch ended after binding {len(bound)}/{probes} Pods")
        finally:
            watcher.close()

    started = time.monotonic_ns()
    cpu_start = cpu_seconds(proc)
    with ThreadPoolExecutor(max_workers=2) as workers:
        sampler = workers.submit(sample)
        binding = workers.submit(watch)
        try:
            spec = probe_spec(workload)
            create_rows(port, [
                (PODS, pod(f"probe-{i:05}", spec, {"bench": "probe", "group": "anchor"}), before)
                for i in range(probes)
            ], parallelism)
            binding.result()
            cpu = cpu_seconds(proc) - cpu_start
        finally:
            done.set()
            sampler.result()
    latencies = [(when - before[name]) / 1e6 for name, when in bound.items()]
    elapsed = (max(bound.values()) - started) / 1e9
    quantiles = statistics.quantiles(latencies, n=100, method="inclusive")
    return {"binds_per_second": probes / elapsed, "bound": len(bound),
            "p50_ms": statistics.median(latencies), "p95_ms": quantiles[94],
            "p99_ms": quantiles[98], "peak_pss_kib": max(peak[0], pss_kib(proc)),
            "apiserver_cpu_seconds": cpu}


def trial(binary, output, args, workload):
    with tempfile.TemporaryDirectory(prefix="scheduler-constraints-") as scratch, output.open("w") as log:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env = {**os.environ, "LITEK8S_HOME": f"{scratch}/home"}
        process = subprocess.Popen(
            [str(binary), "apiserver", "--listen", f"127.0.0.1:{port}", "--no-node",
             "--no-cluster-dns", "--in-cluster-port=0", "--authorization-mode=AlwaysAllow",
             "--node-monitor-grace-period=20m", "--data-dir", f"{scratch}/api"],
            env=env, stdout=log, stderr=subprocess.STDOUT,
        )
        try:
            deadline = time.monotonic() + 30
            while True:
                client = HTTPConnection("127.0.0.1", port, timeout=30)
                try:
                    request(client, "GET", "/readyz")
                    break
                except (OSError, RuntimeError, json.JSONDecodeError):
                    client.close()
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f"API server did not become ready. See {output}")
                    time.sleep(0.1)
            try:
                seed(client, port, args.nodes, args.peers, args.parallelism)
                return measure(client, port, process.pid, workload, args.probes, args.parallelism)
            finally:
                client.close()
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("head", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--nodes", type=int, default=100)
    parser.add_argument("--peers", type=int, default=5000)
    parser.add_argument("--probes", type=int, default=500)
    parser.add_argument("--parallelism", type=int, default=16)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--workloads", nargs="+", default=["plain", "hard-spread", "soft-spread", "affinity"],
                        choices=["plain", "hard-spread", "soft-spread", "affinity"])
    args = parser.parse_args()
    if args.nodes < 3 or args.peers < args.nodes or args.probes < 2 or min(args.parallelism, args.pairs) < 1:
        parser.error("need at least three nodes, one peer per node, and two probes")
    args.output.mkdir(parents=True)
    binaries = {"base": args.base.resolve(strict=True), "head": args.head.resolve(strict=True)}
    with (args.output / "results.jsonl").open("w") as records:
        for workload in args.workloads:
            for pair in range(1, args.pairs + 1):
                sides = ("base", "head") if pair % 2 == 1 else ("head", "base")
                for side in sides:
                    log = args.output / f"{workload}-{pair}-{side}.log"
                    result = trial(binaries[side], log, args, workload)
                    result.update(workload=workload, pair=pair, side=side, nodes=args.nodes,
                                  peers=args.peers, probes=args.probes, parallelism=args.parallelism)
                    line = json.dumps(result)
                    print(line, flush=True)
                    records.write(line + "\n")
                    records.flush()


if __name__ == "__main__":
    main()
