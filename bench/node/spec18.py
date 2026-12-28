"""Guest side of the paired reconciliation benchmark. Disposable VM only."""
import hashlib
import http.client
from contextlib import ExitStack
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import time

import capacity as cap
from probe import kube, kube_tls

CGROUP = Path("/sys/fs/cgroup/system.slice/litek8s.service")
MAPS = "/api/v1/namespaces/default/configmaps"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def snapshot():
    data = cap.sample()
    proc = Path("/proc") / str(data["pid"])
    fds = list((proc / "fd").iterdir())
    watches = 0
    for fd in fds:
        try:
            info = (proc / "fdinfo" / fd.name).read_text()
            watches += sum(line.startswith("inotify wd:") for line in info.splitlines())
        except FileNotFoundError:
            continue
    events = dict(line.split() for line in (CGROUP / "memory.events").read_text().splitlines())
    data.update(watches=watches, fds=len(fds), tasks=len(list((proc / "task").iterdir())),
                oom=int(events["oom"]), oom_kill=int(events["oom_kill"]))
    return data


def counters():
    values = {}
    for line in kube(cap.API, "GET", "/metrics", raw=True).decode().splitlines():
        if not line.startswith(("litek8s_registry_", "litek8s_registration_", "litek8s_aggregation_",
                                "litek8s_watch_ticks_", "litek8s_filesystem_")):
            continue
        metric, _, value = line.partition(" ")
        if metric.endswith("_total") and "{" not in metric:
            key = metric.removeprefix("litek8s_").removesuffix("_total")
            require(key not in values, "duplicate diagnostic counter")
            values[key] = int(value)
    return values


def capabilities(config):
    def ready():
        nodes = cap.items("/api/v1/nodes")
        if len(nodes) != 1 or not cap.ready(nodes[0]):
            return None
        if config["build"] == "B" and "litek8s.dev/plugin-capabilities" not in nodes[0]["metadata"].get("annotations", {}):
            return None
        return nodes[0]
    node = cap.wait(ready)
    settings = cap.request("/litek8s/v1/integrations")
    bits = config["bits"]
    actual = dict(csi=settings["enableCsi"], dra=settings["enableDra"],
                  devicePlugins=Path("/var/lib/kubelet/device-plugins/kubelet.sock").is_socket())
    require(actual == bits, f"unexpected integration settings {actual}")
    if config["build"] == "B":
        ann = node["metadata"]["annotations"]
        require(json.loads(ann["litek8s.dev/plugin-capabilities"]) == bits,
                "unexpected negotiated node capabilities")
    for name in ["plugins_registry", "device-plugins"]:
        root = Path("/var/lib/kubelet") / name
        if root.exists():
            require(not any(p.is_socket() and p.name != "kubelet.sock" for p in root.iterdir()),
                    "unexpected plugin socket")
    if bits["csi"]:
        require(not any(n["spec"].get("drivers") for n in cap.items("/apis/storage.k8s.io/v1/csinodes")),
                "unexpected CSI inventory")
    require(not cap.items("/apis/resource.k8s.io/v1/resourceslices"), "unexpected DRA inventory")
    return actual


def workload(n):
    start = time.monotonic()
    for i in range(n):
        name = f"spec18-{i}"
        cap.request("/apis/apps/v1/namespaces/default/deployments", "POST", cap.deployment(name, 1, 1))
    names = {f"spec18-{i}" for i in range(n)}
    def check():
        pods = cap.items("/api/v1/namespaces/default/pods")
        return len(pods) == n and {p["metadata"]["labels"]["app"] for p in pods if cap.ready(p)} == names
    cap.wait(check, 300)
    return time.monotonic() - start


def watch(count, seconds):
    rv = cap.request(MAPS)["metadata"]["resourceVersion"]
    readers = []
    for _ in range(count):
        conn = http.client.HTTPSConnection("127.0.0.1", 6443, context=kube_tls(), timeout=30)
        conn.request("GET", f"{MAPS}?watch=1&resourceVersion={rv}&timeoutSeconds={seconds + 300}")
        response = conn.getresponse()
        require(response.status == 200, "watch rejected")
        readers.append((conn, response))
    return readers


def deliver(readers):
    start = time.monotonic()
    obj = cap.request(MAPS, "POST", {"apiVersion": "v1", "kind": "ConfigMap",
                                   "metadata": {"name": "spec18-check"}})
    latencies = []
    for conn, response in readers:
        event = json.loads(response.readline())
        require(event["type"] == "ADDED" and event["object"]["metadata"]["uid"] == obj["metadata"]["uid"],
                "wrong watch event")
        latencies.append(time.monotonic() - start)
        response.close()
        conn.close()
    cap.request(MAPS + "/spec18-check", "DELETE")
    return latencies


def process(unit, hashes):
    pid = int(subprocess.check_output(["systemctl", "show", unit, "-p", "MainPID", "--value"]))
    require(os.cpu_count() == 1 and os.path.ismount("/var/lib/litek8s"), "incorrect VM shape")
    require(digest(f"/proc/{pid}/exe") == hashes["binary"], "wrong running binary")
    require(digest("/usr/local/bin/litek8s-shim") == hashes["shim"], "wrong installed shim")
    return pid


def legacy_state():
    root = Path("/var/lib/litek8s/apiserver")
    require((root / "node-agent/runtime-network-profile").is_file(), "node state missing")
    require(not (root / "server-plugin-defaults").exists() and
            not (root / "node-agent/node-plugin-defaults").exists(), "unexpected policy migration")
    return {"node": cap.items("/api/v1/nodes")[0]["metadata"]["uid"],
            "marker": cap.request(MAPS + "/spec18-seed")["metadata"]["uid"]}


def main():
    config = json.loads(Path("/tmp/spec18-input.json").read_text())
    receipt = Path("/run/spec18-seed.json")
    if sys.argv[1:] == ["--seed"]:
        process("spec18-seed", config["seed"])
        require(not any(config["bits"].values()) and not config["flags"], "unexpected seed policy")
        capabilities(dict(build="A", bits=config["bits"]))
        cap.request(MAPS, "POST", {"apiVersion": "v1", "kind": "ConfigMap",
                                   "metadata": {"name": "spec18-seed"}})
        receipt.write_text(json.dumps({"hashes": config["seed"], "state": legacy_state()}))
        return
    pid = process("litek8s", config)
    Path("/run/capacity.pid").write_text(str(pid))
    observed = capabilities(config)
    require(receipt.exists() == ("seed" in config), "unexpected upgrade setup")
    seed = None
    if receipt.exists():
        evidence = json.loads(receipt.read_text())
        require(legacy_state() == evidence["state"], "cluster identity or persisted object lost")
        seed = evidence["hashes"]
    ready = workload(config["pods"])
    pre = snapshot()
    readers = watch(config["watches"], config["seconds"] + config["settle"])
    time.sleep(config["settle"])
    readings = [counters()] if config["diagnostic"] else []
    observers = {}
    with ExitStack() as stack:
        if config["diagnostic"]:
            import spec18_diagnostics as diag
            stack.enter_context(diag.registry(observers))
            stack.enter_context(diag.wakeups(observers, pid))
        samples = [snapshot()]
        start = samples[0]["time"]
        for offset in config["offsets"]:
            time.sleep(max(0, start + offset - time.monotonic()))
            samples.append(snapshot())
    if config["diagnostic"]:
        readings.append(counters())
    latencies = deliver(readers)
    time.sleep(2)
    post = snapshot()
    api = []
    for _ in range(100):
        t = time.monotonic()
        cap.request("/api/v1/nodes")
        api.append(time.monotonic() - t)
    require(post["fds"] <= pre["fds"] + 8, "watch descriptors retained")
    require(capabilities(config) == observed, "integration state changed")
    print(json.dumps(dict(config=config, observed=observed, seed=seed, kernel=platform.release(),
                          arch=platform.machine(), image=cap.IMAGE, ready_s=ready, api_s=api,
                          crun=subprocess.check_output(["crun", "--version"], text=True).splitlines()[0],
                          watch_s=latencies, pre=pre, post=post, samples=samples, counters=readings,
                          observers=observers)))


if __name__ == "__main__":
    main()
