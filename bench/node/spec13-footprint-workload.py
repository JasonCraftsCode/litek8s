#!/usr/bin/env python3
"""Measure a bundled single-node cluster from inside its disposable guest."""

import argparse
import base64
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import socket
import ssl
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.parse

import probe

IMAGE = "docker.io/library/busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662"
DATA = Path("/var/lib/litek8s")
KUBECONFIG = DATA / "kubeconfig"
APISERVER_DATA = DATA / "apiserver"
CRUN_DATA = APISERVER_DATA / "node-agent/crun"
EVIDENCE = Path("evidence")
UNIT = "litek8s.service"
GROUPS = {"server": "system.slice/litek8s.service", "shims": "litek8s/shims", "runtime": "litek8s"}
NODE = socket.gethostname().split(".")[0]
NODE_PATH = f"/api/v1/nodes/{NODE}"
LEASE_PATH = f"/apis/coordination.k8s.io/v1/namespaces/kube-node-lease/leases/{NODE}"
REQUEST_SECS = 2
WAIT_SECS = 150


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def command(*args, timeout=15, input=None):
    result = subprocess.run(args, input=input, text=True, capture_output=True, timeout=timeout)
    require(result.returncode == 0, f"{args!r} exited {result.returncode}: {result.stderr.strip()}")
    return result.stdout


def kubectl(*args, **kwargs):
    return command("./kubectl", "--kubeconfig", str(KUBECONFIG),
                   "--cache-dir", "/tmp/spec13-kubectl-cache", "--request-timeout=5s", *args, **kwargs)


def timestamp():
    return time.monotonic_ns() // 1000


def record(file, row):
    with (EVIDENCE / file).open("a") as stream:
        print(json.dumps({"monotonic_us": timestamp(), **row}), file=stream)


def key_values(raw):
    return {key.rstrip(":"): int(value) for key, value, *_ in map(str.split, raw.splitlines())}


def memory_sample():
    # Only visit the two orchestrator cgroups for per-process smaps. The
    # runtime parent cgroup includes both shims and the workload containers.
    cgroups, processes = {}, []
    for role, group in GROUPS.items():
        directory = Path(probe.CG) / group
        current = probe.read(directory / "memory.current").strip()
        if current:  # groups can disappear during restart
            cgroups[role] = {"memory_bytes": int(current),
                             "cpu": key_values(probe.read(directory / "cpu.stat")),
                             "memory_events": key_values(probe.read(directory / "memory.events"))}
        if role == "runtime":
            continue
        for pid in probe.read(directory / "cgroup.procs").split():
            smaps = probe.read(f"/proc/{pid}/smaps_rollup")
            pss = {key: int(value.split()[0]) for key, value in
                   (line.split(":", 1) for line in smaps.splitlines() if line.startswith("Pss"))}
            if pss:
                processes.append({"pid": int(pid), "comm": probe.comm_of(pid), "role": role, **pss})
    mem = key_values(Path("/proc/meminfo").read_text())
    cpu = [int(value) for value in Path("/proc/stat").read_text().splitlines()[0].split()[1:9]]
    return {"monotonic_us": timestamp(), "processes": processes, "cgroups": cgroups,
            "guest_busy_ticks": sum(cpu) - cpu[3] - cpu[4],
            "mem_available_kib": mem["MemAvailable"], "mem_total_kib": mem["MemTotal"],
            "swap_total_kib": mem["SwapTotal"], "oom_kill": key_values(Path("/proc/vmstat").read_text())["oom_kill"]}


class Sampler:
    def __init__(self):
        self.samples = []
        self.done = threading.Event()
        self.worker = threading.Thread(target=self.loop)
        self.error = None

    def capture(self):
        sample = memory_sample()
        record("samples.jsonl", sample)
        self.samples.append(sample)

    def loop(self):
        try:
            while not self.done.wait(1):
                self.capture()
        except Exception as error:
            self.error = error

    def __enter__(self):
        self.capture()
        self.worker.start()
        return self

    def __exit__(self, *exc):
        self.done.set()
        self.worker.join()
        self.capture()
        if self.error:
            raise self.error


def load_api_context():
    config = json.loads(kubectl("config", "view", "--raw", "--minify", "-o", "json"))
    cluster = config["clusters"][0]["cluster"]
    user = config["users"][0]["user"]
    context = ssl.create_default_context(cadata=base64.b64decode(cluster["certificate-authority-data"]).decode("ascii"))
    with tempfile.TemporaryDirectory(prefix="spec13-client-") as directory:
        cert = Path(directory) / "cert.pem"
        key = Path(directory) / "key.pem"
        cert.write_bytes(base64.b64decode(user["client-certificate-data"]))
        key.write_bytes(base64.b64decode(user["client-key-data"]))
        context.load_cert_chain(cert, key)
    return context


def api_get(path, *, context, timeout=REQUEST_SECS):
    client = http.client.HTTPSConnection("127.0.0.1", 6443, timeout=timeout, context=context)
    try:
        client.request("GET", path)
        response = client.getresponse()
        return response.status, response.read()
    finally:
        client.close()


def ready(obj):
    return next((condition for condition in obj.get("status", {}).get("conditions", [])
                 if condition["type"] == "Ready"), {"status": "Absent"})


def resources():
    pod_labels = {"app": "web"}
    container = {"name": "web", "image": IMAGE, "imagePullPolicy": "IfNotPresent",
                 "command": ["httpd", "-f", "-p", "8080", "-h", "/data"],
                 "readinessProbe": {"tcpSocket": {"port": 8080}, "periodSeconds": 1},
                 "volumeMounts": [{"name": "data", "mountPath": "/data"}]}
    return [
        {"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": "data"},
         "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "16Mi"}}}},
        {"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web"},
         "spec": {"replicas": 1, "selector": {"matchLabels": pod_labels},
                  "template": {"metadata": {"labels": pod_labels}, "spec": {"containers": [container],
                               "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]}}}},
        {"apiVersion": "v1", "kind": "Service", "metadata": {"name": "web"},
         "spec": {"selector": pod_labels, "ports": [{"port": 80, "targetPort": 8080}]}},
        {"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "client"},
         "spec": {"containers": [{"name": "client", "image": IMAGE, "imagePullPolicy": "IfNotPresent",
                                  "command": ["sleep", "3600"]}]}},
    ]


class Workload:
    def __init__(self):
        self.uid = None
        self.api_context = None
        self.api_latencies = []
        self.service_latencies = []
        self.startups = []
        self.cycles = []

    def get(self, path):
        status, body = self.probe_api(path, "available")
        require(status == 200, f"{path} returned HTTP {status}")
        return json.loads(body)

    def probe_api(self, path, stage):
        start = timestamp()
        try:
            status, body = api_get(path, context=self.api_context)
        except (OSError, http.client.HTTPException) as error:
            record("probes.jsonl", {"probe": "api", "path": path, "stage": stage,
                                    "ms": (timestamp() - start) / 1000, "error": str(error)})
            raise
        record("probes.jsonl", {"probe": "api", "path": path, "stage": stage,
                                "ms": (timestamp() - start) / 1000, "status": status})
        return status, body

    def node(self, obj, stage):
        condition = ready(obj)
        uid = obj["metadata"]["uid"]
        record("readiness.jsonl", {"stage": stage, "node_uid": uid, "condition": condition,
                                   "resource_version": obj["metadata"]["resourceVersion"]})
        require(condition["status"] == "True" and self.uid in (None, uid), f"Node {NODE} lost readiness or identity")
        self.uid = uid
        return obj

    def available(self):
        status, _ = self.probe_api("/readyz", "available")
        require(status == 200, f"/readyz returned HTTP {status}")
        return self.node(self.get(NODE_PATH), "available")

    def node_checkpoint(self):
        query = urllib.parse.urlencode({"fieldSelector": f"metadata.name={NODE}"})
        nodes = self.get(f"/api/v1/nodes?{query}")
        require(len(nodes["items"]) == 1, "expected one matching bundled Node")
        self.node(nodes["items"][0], "watch start")
        return nodes["metadata"]["resourceVersion"]

    def start(self, action):
        old_pid = int(command("systemctl", "show", UNIT, "-p", "MainPID", "--value"))
        old_lease_rv = self.get(LEASE_PATH)["metadata"]["resourceVersion"] if action == "restart" else None
        command("systemctl", action, "--no-block", UNIT)
        deadline = time.monotonic() + WAIT_SECS
        api_ready = None
        while time.monotonic() < deadline:
            # Read named properties together to avoid recording different
            # service generations while systemd is processing the restart.
            started = command("systemctl", "show", UNIT, "-p", "MainPID", "-p",
                              "ExecMainStartTimestampMonotonic")
            properties = dict(line.split("=", 1) for line in started.splitlines())
            pid = int(properties["MainPID"])
            start = int(properties["ExecMainStartTimestampMonotonic"])
            if pid and pid != old_pid and start:
                if self.api_context is None:
                    if not KUBECONFIG.is_file():
                        time.sleep(0.15)
                        continue
                    self.api_context = load_api_context()
                try:
                    status, _ = self.probe_api("/readyz", action)
                except ConnectionRefusedError:
                    time.sleep(0.15)
                    continue
                require(status in (200, 503), f"/readyz returned HTTP {status} during {action}")
                if status == 200:
                    if api_ready is None:
                        api_ready = timestamp()
                    status, body = self.probe_api(NODE_PATH, action)
                    require(status in (200, 404), f"Node GET returned HTTP {status} during {action}")
                    if status == 200:
                        node = json.loads(body)
                        if self.uid is not None or ready(node)["status"] == "True":
                            self.node(node, action)
                            if old_lease_rv is not None:
                                lease = self.get(LEASE_PATH)
                                if lease["metadata"]["resourceVersion"] == old_lease_rv:
                                    # WAL replay can expose a Ready Node before
                                    # the local agent registers and renews its lease.
                                    time.sleep(0.15)
                                    continue
                            row = {"action": action, "pid": pid, "systemd_start_us": start,
                                   "api_ready_ms": (api_ready - start) / 1000,
                                   "node_ready_ms": (timestamp() - start) / 1000}
                            record("readiness.jsonl", row)
                            self.startups.append(row)
                            return
                        record("readiness.jsonl", {"stage": action, "condition": ready(node)})
                    else:
                        require(self.uid is None, "Node disappeared after service restart")
            time.sleep(0.15)
        raise RuntimeError(f"API and Node did not reach readiness after {action}")

    def idle(self, seconds):
        time.sleep(10)
        self.available()
        rv = self.node_checkpoint()
        first = memory_sample()
        self.watch_node(rv, seconds, "idle watch")
        last = memory_sample()
        record("idle-boundaries.jsonl", first)
        record("idle-boundaries.jsonl", last)
        self.available()
        return first, last

    def watch_node(self, rv, seconds, stage):
        query = urllib.parse.urlencode({"watch": "true", "fieldSelector": f"metadata.name={NODE}",
                                        "resourceVersion": rv, "timeoutSeconds": seconds})
        start = timestamp()
        status, events = api_get(f"/api/v1/nodes?{query}", timeout=seconds + REQUEST_SECS, context=self.api_context)
        elapsed = (timestamp() - start) / 1000
        record("readiness.jsonl", {"stage": stage, "status": status, "ms": elapsed,
                                   "from_resource_version": rv})
        require(status == 200 and elapsed >= (seconds - 0.5) * 1000, f"{stage} ended early, HTTP {status}")
        for line in events.splitlines():
            event = json.loads(line)
            require(event["type"] in ("ADDED", "MODIFIED"), f"unexpected Node watch event: {event}")
            self.node(event["object"], stage)

    def wait(self, check, message):
        deadline = time.monotonic() + WAIT_SECS
        while time.monotonic() < deadline:
            self.available()
            result = check()
            if result:
                return result
            time.sleep(0.25)
        raise RuntimeError(message)

    def pod(self, ns, app, excluded_uid=None):
        path = f"/api/v1/namespaces/{ns}"

        def find():
            pods = self.get(f"{path}/pods")["items"]
            for pod in pods:
                meta = pod["metadata"]
                matches = meta.get("labels", {}).get("app") == "web" if app == "web" else meta["name"] == app
                if not matches or meta["uid"] == excluded_uid or meta.get("deletionTimestamp"):
                    continue
                if ready(pod)["status"] != "True":
                    continue
                require(pod["spec"]["nodeName"] == NODE, f"{app} was not scheduled on {NODE}")
                if app == "web":
                    code, body = self.probe_api(f"{path}/endpoints/web", "endpoint convergence")
                    if code == 404:
                        continue
                    require(code == 200, f"Endpoints GET returned HTTP {code}")
                    endpoints = json.loads(body)
                    if not any(addr.get("targetRef", {}).get("uid") == meta["uid"]
                               for subset in endpoints.get("subsets", []) for addr in subset.get("addresses", [])):
                        continue
                return pod
            return None

        return self.wait(find, f"{ns}/{app} did not reach readiness with its current Service endpoint")

    def gone(self, path):
        status, _ = self.probe_api(path, "delete")
        require(status in (200, 404), f"unexpected delete poll response for {path}: HTTP {status}")
        return status == 404

    def claim(self, ns):
        claim = self.get(f"/api/v1/namespaces/{ns}/persistentvolumeclaims/data")
        require(claim["status"]["phase"] == "Bound" and claim["spec"]["storageClassName"] == "local-path",
                "PVC did not bind through the bundled default StorageClass")
        volume = self.get(f"/api/v1/persistentvolumes/{claim['spec']['volumeName']}")
        uid = claim["metadata"]["uid"]
        require(volume["metadata"]["annotations"]["pv.kubernetes.io/provisioned-by"] == "litek8s.dev/local-path"
                and volume["spec"]["claimRef"]["uid"] == uid, "expected bundled local PV bound to this claim")
        name = volume["metadata"]["name"]
        require(Path(volume["spec"]["local"]["path"]) == DATA / "volumes" / name,
                "PV does not declare a bundled local path")
        path = CRUN_DATA / "volumes" / f"litek8s-pv-{name}"
        require(path.is_dir() and on_data_disk(path), f"local PV backing {path} is not on the attached data disk")
        return {"claim_uid": uid, "volume_uid": volume["metadata"]["uid"], "path": str(path)}

    def prove(self, ns, stage, pod, claim, cluster_ip, expected):
        self.available()
        require(self.claim(ns) == claim, "local claim or volume identity changed")
        name = pod["metadata"]["name"]
        checksum = kubectl("-n", ns, "exec", name, "--", "sha256sum", "/data/payload").split()[0]
        on_disk = hashlib.sha256((Path(claim["path"]) / "payload").read_bytes()).hexdigest()
        record("checksums.jsonl", {"stage": stage, "namespace": ns, "pod_uid": pod["metadata"]["uid"],
                                  "image_id": pod["status"]["containerStatuses"][0]["imageID"],
                                  **claim, "expected": expected, "pod_sha256": checksum, "disk_sha256": on_disk})
        require(checksum == on_disk == expected, f"PVC checksum mismatch after {stage}")
        fqdn = f"web.{ns}.svc.cluster.local."
        for _ in range(5):
            self.available()
            for probe_name, target, args in (
                ("dns", fqdn, ("nslookup", fqdn)),
                ("cluster_ip_http", cluster_ip, ("wget", "-q", "-T", "2", "-O-", f"http://{cluster_ip}/payload")),
                ("service_dns_http", fqdn, ("wget", "-q", "-T", "2", "-O-", f"http://{fqdn}/payload")),
            ):
                start = timestamp()
                row = {"probe": probe_name, "stage": stage, "namespace": ns, "target": target}
                try:
                    output = kubectl("-n", ns, "exec", "client", "--", *args, timeout=6)
                    if probe_name == "dns":
                        require(any(line.split() == ["Address:", cluster_ip] for line in output.splitlines()),
                                f"DNS did not resolve {fqdn} to {cluster_ip}: {output.strip()}")
                    else:
                        require(hashlib.sha256(output.encode()).hexdigest() == expected, "wrong HTTP payload checksum")
                except Exception as error:
                    record("probes.jsonl", {**row, "ms": (timestamp() - start) / 1000, "error": str(error)})
                    raise
                elapsed = (timestamp() - start) / 1000
                record("probes.jsonl", {**row, "ms": elapsed, "ok": True})
                if probe_name == "service_dns_http":
                    self.service_latencies.append(elapsed)
            time.sleep(0.2)

        for _ in range(20):
            start = timestamp()
            pods = self.get(f"/api/v1/namespaces/{ns}/pods")["items"]
            self.api_latencies.append((timestamp() - start) / 1000)
            require(any(p["metadata"]["uid"] == pod["metadata"]["uid"] for p in pods), "Pod LIST did not return the web Pod")

    def cycle(self, number):
        ns = f"footprint-{number}"
        rv = self.node_checkpoint()
        manifest = {"apiVersion": "v1", "kind": "List", "items": resources()}
        (EVIDENCE / f"{ns}.json").write_text(json.dumps(manifest, indent=2) + "\n")
        kubectl("create", "namespace", ns)
        start = timestamp()
        kubectl("-n", ns, "create", "-f", "-", input=json.dumps(manifest))
        cluster_ip = self.get(f"/api/v1/namespaces/{ns}/services/web")["spec"]["clusterIP"]
        web = self.pod(ns, "web")
        deploy_ms = (timestamp() - start) / 1000
        self.pod(ns, "client")
        claim = self.claim(ns)
        payload = f"Spec 13 persistent payload, lifecycle {number}\n" * 256
        expected = hashlib.sha256(payload.encode()).hexdigest()
        original_uid = web["metadata"]["uid"]
        kubectl("-n", ns, "exec", "-i", web["metadata"]["name"], "--", "sh", "-ec",
                "cat > /data/payload; sync", input=payload)
        self.prove(ns, "initial", web, claim, cluster_ip, expected)

        start = timestamp()
        kubectl("-n", ns, "delete", "pod", web["metadata"]["name"], "--grace-period=1", "--wait=false")
        web = self.pod(ns, "web", excluded_uid=original_uid)
        replacement_ms = (timestamp() - start) / 1000
        self.prove(ns, "replacement", web, claim, cluster_ip, expected)

        self.watch_node(rv, 1, "pre-restart Node watch replay")
        self.start("restart")
        rv = self.node_checkpoint()
        web = self.pod(ns, "web", excluded_uid=original_uid)
        self.pod(ns, "client")
        self.prove(ns, "restart", web, claim, cluster_ip, expected)
        kubectl("delete", "namespace", ns, "--wait=false")
        self.wait(lambda: self.gone(f"/api/v1/namespaces/{ns}"), f"namespace {ns} did not delete")
        self.wait(lambda: not Path(claim["path"]).exists(), f"local volume for {ns} was not reclaimed")
        self.watch_node(rv, 1, "post-restart Node watch replay")
        self.cycles.append({"deploy_ms": deploy_ms, "replacement_ms": replacement_ms})


def on_data_disk(path):
    return path.stat().st_dev == DATA.stat().st_dev != Path("/").stat().st_dev


def check_storage():
    wal = APISERVER_DATA / "objects.wal"
    blobs = CRUN_DATA / "images/blobs/sha256"
    require(wal.is_file() and wal.stat().st_size > 0 and on_data_disk(wal), "expected a populated WAL on the data disk")
    require(blobs.is_dir() and any(blobs.iterdir()) and on_data_disk(blobs), "expected a populated crun image cache on the data disk")
    record("storage.jsonl", {"wal": str(wal), "wal_bytes": wal.stat().st_size, "image_blobs": str(blobs)})


def gates(samples, idle_pss, floor):
    minimum = min(row["mem_available_kib"] for row in samples)
    kills = max(row["oom_kill"] for row in samples)
    cgroup_kills = max((cg["memory_events"].get("oom_kill", 0) for row in samples
                        for cg in row["cgroups"].values()), default=0)
    return {"mem_available_above_floor": minimum > floor * 1024,
            "no_oom_kills": kills == cgroup_kills == 0,
            "no_swap": all(row["swap_total_kib"] == 0 for row in samples),
            "idle_pss_at_most_65_mib": 0 < idle_pss <= 65 * 1024}


def percentile_99(values):
    return sorted(values)[math.ceil(len(values) * 0.99) - 1]


def summarize(sampler, workload, idle, floor, cpus, cycles, idle_seconds):
    first, last = idle
    samples = [first, *sampler.samples, last]
    idle_samples = [row for row in samples if first["monotonic_us"] <= row["monotonic_us"] <= last["monotonic_us"]]
    duration_us = last["monotonic_us"] - first["monotonic_us"]
    require(all(any(p["role"] == "server" for p in row["processes"]) for row in idle_samples),
            "one or more idle samples lack server PSS")
    require(any(p["role"] == "shims" for row in samples for p in row["processes"]), "no loaded shim PSS was sampled")
    idle_pss = statistics.median(sum(p["Pss"] for p in row["processes"]) for row in idle_samples)
    gates_result = gates(samples, idle_pss, floor)
    server_start, server_end = (row["cgroups"]["server"] for row in idle)
    result = {"schema": 1, "passed": all(gates_result.values()), "gates": gates_result,
              "profile": {"ram_mib": 512, "vcpus": cpus, "floor_mib": floor, "idle_seconds": idle_seconds,
                          "cycles": cycles, "image": IMAGE, "cache": "fresh VM, cold first cycle"},
              "idle_pss_kib": idle_pss,
              "peak_pss_kib": max(sum(p["Pss"] for p in row["processes"]) for row in samples),
              "idle_server_cgroup_bytes": statistics.median(row["cgroups"]["server"]["memory_bytes"] for row in idle_samples),
              "peak_server_cgroup_bytes": max(row["cgroups"].get("server", {}).get("memory_bytes", 0) for row in samples),
              "peak_runtime_cgroup_bytes": max(row["cgroups"].get("runtime", {}).get("memory_bytes", 0) for row in samples),
              "idle_server_cpu_pct_one_core": 100 * (server_end["cpu"]["usage_usec"] - server_start["cpu"]["usage_usec"]) / duration_us,
              "idle_guest_cpu_pct_one_core": 100 * (last["guest_busy_ticks"] - first["guest_busy_ticks"]) * 1e6 / (probe.TICK * duration_us),
              "min_mem_available_kib": min(row["mem_available_kib"] for row in samples),
              "oom_kills_since_boot": max(row["oom_kill"] for row in samples), "sample_count": len(samples),
              "api_ready_ms": workload.startups[0]["api_ready_ms"], "node_ready_ms": workload.startups[0]["node_ready_ms"],
              "restart_api_ready_ms": statistics.median(row["api_ready_ms"] for row in workload.startups[1:]),
              "restart_node_ready_ms": statistics.median(row["node_ready_ms"] for row in workload.startups[1:]),
              "deploy_ms": statistics.median(row["deploy_ms"] for row in workload.cycles),
              "cold_deploy_ms": workload.cycles[0]["deploy_ms"],
              "warm_deploy_ms": statistics.median(row["deploy_ms"] for row in workload.cycles[1:]),
              "replacement_ms": statistics.median(row["replacement_ms"] for row in workload.cycles),
              "api_list_p99_ms": percentile_99(workload.api_latencies),
              "service_dns_http_p99_ms": percentile_99(workload.service_latencies),
              "service_dns_http_probes": len(workload.service_latencies), "lifecycles": workload.cycles}
    (EVIDENCE / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    require(result["passed"], f"resource gate failed: {gates_result}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("floor", type=int)
    parser.add_argument("idle", type=int)
    parser.add_argument("cycles", type=int)
    parser.add_argument("cpus", type=int)
    args = parser.parse_args()
    workload = Workload()
    with Sampler() as sampler:
        workload.start("start")
        idle = workload.idle(args.idle)
        for number in range(1, args.cycles + 1):
            workload.cycle(number)
            check_storage()
    summarize(sampler, workload, idle, args.floor, args.cpus, args.cycles, args.idle)


if __name__ == "__main__":
    main()
