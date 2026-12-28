"""Linux capacity fixture. Run only inside a disposable bench/vm.sh guest."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
import threading
from pathlib import Path
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote

from probe import busybox_image, kube, kube_tls

API = "https://127.0.0.1:6443"
NS = "/api/v1/namespaces"
HOT, QUIET = "capacity", "capacity-peer"
IMAGE = busybox_image(os.uname().machine)


clients = threading.local()


def request(path, method="GET", body=None):
    # Reuse one mutually authenticated connection per producer so a busy loop
    # measures API operations instead of connection setup and TIME_WAIT.
    if not hasattr(clients, "conn"):
        clients.conn = http.client.HTTPSConnection("127.0.0.1", 6443, context=kube_tls(), timeout=10)
    data = json.dumps(body).encode() if body is not None else None
    clients.conn.request(method, path, data, {"Content-Type": "application/json"})
    response = clients.conn.getresponse()
    content = response.read()
    if response.status >= 400:
        raise HTTPError(path, response.status, content.decode(), response.headers, None)
    return json.loads(content)


def items(path):
    return request(path)["items"]


def ready(item):
    return any(c["type"] == "Ready" and c["status"] == "True"
               for c in item.get("status", {}).get("conditions", []))


def wait(predicate, timeout=180):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.25)
    raise RuntimeError(f"timed out waiting for {predicate.__name__}")


def roles(nodes):
    wait(lambda: {n["metadata"]["name"] for n in items("/api/v1/nodes") if ready(n)} == set(nodes))
    if len(nodes) == 1:
        return {nodes[0]: "single"}

    def voters():
        servers = request("/apis/server.litek8s.dev/v1/servers")["servers"]
        if ({s["name"] for s in servers if s["voter"]} == set(nodes[:3])
                and sum(s["leader"] for s in servers) == 1):
            return {**{s["name"]: "leader" if s["leader"] else "follower" for s in servers},
                    **dict.fromkeys(nodes[3:], "worker")}

    return wait(voters)


def deployments(ns):
    return f"/apis/apps/v1/namespaces/{ns}/deployments"


def deployment(name, replicas, generation, log_bytes=0):
    labels = {"app": name}
    # One log writer per replica. Each iteration emits exactly log_bytes including LF.
    command = f"while :; do printf '%0{log_bytes - 1}d\\n' 0; sleep 1; done" if log_bytes else "exec sleep 86400"
    return {"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name},
            "spec": {"replicas": replicas, "selector": {"matchLabels": labels},
                     "template": {"metadata": {"labels": {**labels, "generation": str(generation)}},
                                  "spec": {"terminationGracePeriodSeconds": 1, "containers": [
                                      {"name": "app", "image": IMAGE, "imagePullPolicy": "IfNotPresent",
                                       "command": ["sh", "-ec", command],
                                       "resources": {"requests": {"cpu": "5m", "memory": "4Mi"}}}]}}}}


def metrics():
    values = {}
    for line in kube(API, "GET", "/metrics", raw=True).decode().splitlines():
        if line.startswith(("litek8s_controller_", "litek8s_store_")):
            name, value = line.rsplit(" ", 1)
            values[name] = float(value)
    return values


def load(pods, generation, logs, replace):
    path = deployments(HOT)
    body = deployment("work", pods, generation, logs)
    started = time.monotonic()
    if replace:
        path += "/work"
        body["metadata"]["resourceVersion"] = request(path)["metadata"]["resourceVersion"]
    request(path, "PUT" if replace else "POST", body)
    times = {}

    def converged():
        current = items(f"{NS}/{HOT}/pods")
        for pod in current:
            meta = pod["metadata"]
            if meta["labels"].get("generation") == str(generation) and ready(pod):
                times.setdefault(meta["uid"], (time.monotonic() - started) * 1000)
        if len(current) == pods and all(p["metadata"]["uid"] in times and ready(p) for p in current):
            return current

    current = wait(converged)
    if logs:
        path = f"{NS}/{HOT}/pods/{current[0]['metadata']['name']}/log"
        wait(lambda: any(len(line) == logs - 1 for line in kube(API, "GET", path, raw=True).splitlines()))
    return [times[p["metadata"]["uid"]] for p in current]


def setup(namespaces, series):
    for name in [HOT, QUIET] + [f"empty-{i}" for i in range(namespaces)]:
        request(NS, "POST", {"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": name}})
    if series:
        for i in range(series):
            request(deployments(HOT), "POST", deployment(f"series-{i}", 0, 0))
        metric = quote('kube_deployment_spec_replicas{namespace="capacity"}')
        expected = {f"series-{i}" for i in range(series)}
        wait(lambda: expected <= {v["metric"]["deployment"] for v in
                                  request("/prometheus/api/v1/query?query=" + metric)["data"]["result"]})
    return metrics()


def cleanup(namespaces):
    names = {HOT, QUIET} | {f"empty-{i}" for i in range(namespaces)}
    for name in names:
        request(f"{NS}/{name}", "DELETE")
    wait(lambda: not any(n["metadata"]["name"] in names for n in items(NS)))
    for resource in ("/api/v1/pods", "/apis/apps/v1/deployments", "/api/v1/configmaps"):
        if any(o["metadata"]["namespace"] in names for o in items(resource)):
            raise RuntimeError(f"objects survived namespace deletion: {resource}")


def churn(deadline, seed, prefix="key-", start=None, rate=0):
    # Bounded hot set. Compare every last successful write to an unfiltered list.
    path = f"{NS}/{HOT}/configmaps"
    latest = {}
    iteration = 0
    while time.monotonic() < deadline:
        if rate:
            due = start + iteration / rate
            if due >= deadline:
                time.sleep(max(0, deadline - time.monotonic()))
                break
            time.sleep(max(0, due - time.monotonic()))
        key = f"{prefix}{(iteration + seed) % 32}"
        body = {"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": key},
                "data": {"value": str(iteration)}}
        if key in latest:
            body["metadata"]["resourceVersion"] = latest[key]["metadata"]["resourceVersion"]
            latest[key] = request(f"{path}/{key}", "PUT", body)
        else:
            latest[key] = request(path, "POST", body)
        iteration += 1
    actual = {o["metadata"]["name"]: o["data"] for o in items(path) if o["metadata"]["name"].startswith(prefix)}
    if len(latest) != 32 or actual != {k: v["data"] for k, v in latest.items()}:
        raise RuntimeError("hot namespace failed to converge")
    return iteration


def traffic(seconds, saturate, seed, writers=1, rate=0):
    if not 1 <= writers <= 8:
        raise ValueError("expected 1 to 8 writers")
    before = metrics()
    latencies, failures = [], []
    start = time.monotonic()
    deadline = start + seconds
    path = deployments(QUIET)
    peer_ms = None
    with ThreadPoolExecutor(max_workers=writers) as pool:
        tasks = [pool.submit(churn, deadline, seed, f"key-{i}-", start, rate) for i in range(writers)] if saturate else []
        if saturate:
            time.sleep(1)
            peer_start = time.monotonic()
            request(path, "POST", deployment("peer", 1, 1))
            wait(lambda: any(ready(p) for p in items(f"{NS}/{QUIET}/pods")), seconds - 1)
            peer_ms = (time.monotonic() - peer_start) * 1000
            if any(t.done() for t in tasks) or time.monotonic() >= deadline:
                raise RuntimeError("no peer progress during churn")
        while time.monotonic() < deadline:
            tick = time.monotonic()
            try:
                items(f"{NS}/{HOT}/pods")
                latencies.append((time.monotonic() - tick) * 1000)
            except (HTTPError, URLError, TimeoutError) as exc:
                failures.append(str(exc))
            time.sleep(max(0, .05 - (time.monotonic() - tick)))
        counts = [task.result() for task in tasks]
    if saturate:
        peer = items(f"{NS}/{QUIET}/pods")
        if len(peer) != 1 or not ready(peer[0]):
            raise RuntimeError("peer did not converge")
    return {"before": before, "after": metrics(), "latencies_ms": latencies, "failures": failures,
            "writes": sum(counts), "writer_counts": counts, "peer_ready_ms": peer_ms}


def executable_pss(lines, device, inode):
    """Attribute executable mappings by identity, including replaced files."""
    total = 0
    reading = False
    found = False
    for line in lines:
        fields = line.split(None, 5)
        if len(fields) >= 5 and "-" in fields[0]:
            if reading:
                raise ValueError("missing executable PSS")
            reading = ("x" in fields[1] and int(fields[4]) == inode
                       and tuple(int(v, 16) for v in fields[3].split(":")) == device)
        elif reading and line.startswith("Pss:"):
            if fields[2] != "kB":
                raise ValueError("unknown executable PSS unit")
            total += int(fields[1])
            found = True
            reading = False
    if not found or reading:
        raise ValueError("missing executable PSS")
    return total


def sample(process_cpu=False):
    cg = Path("/sys/fs/cgroup")
    service = cg / "system.slice/litek8s.service"
    shims = cg / "litek8s/shims"
    # Count the server with its embedded agent once. Include every helper in
    # the service cgroup plus the monitors in their separate runtime cgroup.
    def pids(group):
        return {int(p) for file in group.rglob("cgroup.procs") for p in file.read_text().split()}

    def pss(pid):
        status = Path(f"/proc/{pid}/smaps_rollup").read_text()
        return {line.split(":")[0]: int(line.split()[1]) for line in status.splitlines()
                if line.startswith(("Pss:", "Pss_Anon:", "Pss_File:"))}

    core = int(Path("/run/capacity.pid").read_text())
    monitors = pids(shims)
    members = pids(service)
    if process_cpu:
        # A fork/exec can briefly share this group. Use only the server's
        # own CPU and still require a clean sample and the original PID.
        for _ in range(10):
            if core not in members or members == {core}:
                break
            time.sleep(0.01)
            members = pids(service)
    if members != {core}:
        raise RuntimeError(f"missing or mixed service identity: expected {core}, got {sorted(members)}")
    for pid in monitors:
        if Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[1:2] != [b"crun-shim"]:
            raise RuntimeError("unexpected monitor identity")
    processes = {core} | monitors
    sizes = {p: pss(p) for p in processes}
    net = Path("/sys/class/net/litek8s-wg/statistics")
    archive = Path("/var/lib/litek8s/node/logs")
    cpu = dict(line.split() for line in (service / "cpu.stat").read_text().splitlines())
    attribution = {}
    if process_cpu:
        proc = Path(f"/proc/{core}")
        if not (proc / "exe").samefile("/usr/local/bin/litek8s"):
            raise RuntimeError("unexpected server executable")
        fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
        ticks = int(fields[11]) + int(fields[12])  # utime + stime, never children
        hz = os.sysconf("SC_CLK_TCK")
        exe = (proc / "exe").stat()
        device = (os.major(exe.st_dev), os.minor(exe.st_dev))
        with (proc / "smaps").open(errors="replace") as lines:
            code = executable_pss(lines, device, exe.st_ino)
        attribution = dict(start_ticks=int(fields[19]), cpu_ticks=ticks, hz=hz,
                           exe_code_kib=code, minor_faults=int(fields[7]), major_faults=int(fields[9]))
        cpu["usage_usec"] = ticks * 1_000_000 // hz
    monitor_cpu = dict(line.split() for line in (shims / "cpu.stat").read_text().splitlines()) if shims.exists() else {}
    return {**attribution, "time": time.monotonic(), "pid": core, "core_kib": sizes[core]["Pss"],
            "all_kib": sum(s["Pss"] for s in sizes.values()), "core_pss_kib": sizes[core],
            "monitor_cpu_us": int(monitor_cpu.get("usage_usec", 0)),
            "processes": len(sizes), "cpu_us": int(cpu["usage_usec"]),
            "cgroup_bytes": int((service / "memory.current").read_text()),
            "available_kib": int(next(l for l in Path("/proc/meminfo").read_text().splitlines()
                                      if l.startswith("MemAvailable:")).split()[1]),
            "mesh_tx_bytes": int((net / "tx_bytes").read_text()) if net.exists() else 0,
            "archive_bytes": sum(f.stat().st_size for f in archive.rglob("*") if f.is_file())}


if __name__ == "__main__":
    action, *args = sys.argv[1:]
    if action == "roles":
        result = roles(args)
    elif action == "setup":
        result = setup(*map(int, args))
    elif action == "load":
        result = load(*map(int, args))
    elif action == "traffic":
        result = traffic(*map(int, args))
    elif action == "cleanup":
        result = cleanup(*map(int, args))
    elif action in ("sample", "sample-process"):
        result = []
        start = time.monotonic()
        for i in range(int(args[0]) + 1):
            time.sleep(max(0, start + i - time.monotonic()))
            result.append(sample(process_cpu=action == "sample-process"))
    else:
        raise ValueError(action)
    print(json.dumps(result))
