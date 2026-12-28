"""Run a small Deployment/Service lifecycle against a disposable Linux cluster."""

import base64
import contextlib
from datetime import datetime, timezone
import hashlib
import http.client
import json
import math
import pathlib
import re
import ssl
import statistics
import subprocess
import sys
import threading
import time
import urllib.parse

IMAGE = "docker.io/library/busybox:1.36.1"
NAMESPACE = "core-pgo"
LEADERS = "/apis/server.litek8s.dev/v1/servers"
PEER = "--server=https://192.168.77.53:6443"
TLS_NAME = "--tls-server-name=kubernetes.default.svc"
PODS = f"/api/v1/namespaces/{NAMESPACE}/pods?labelSelector=app%3Dweb"
SERVICE_NAME = f"web.{NAMESPACE}.svc.cluster.local"
SERVICE_ROUTES = ("dns", "cluster-ip")
DEFAULT_LIST_SAMPLES = 200


class Workload:
    def __init__(self, directory, kubectl, unit, topology, list_batch=0, list_samples=DEFAULT_LIST_SAMPLES):
        self.directory = pathlib.Path(directory)
        self.list_batch = list_batch
        self.list_samples = list_samples
        self.kubectl = [kubectl, "--kubeconfig", str(self.directory / "client.kubeconfig"),
                        "--cache-dir", str(self.directory / "kubectl-cache")]
        if topology == "worker":
            self.kubectl.extend(["--server=https://192.168.77.52:6443", TLS_NAME])
        self.unit = unit
        self.ns = ["-n", NAMESPACE]
        self.pid = int(self.command("systemctl", "show", "-p", "MainPID", "--value", unit))

    @staticmethod
    def command(*args, input=None, timeout=90):
        return subprocess.run(args, input=input, text=True, stdout=subprocess.PIPE, check=True,
                              timeout=timeout).stdout

    def k(self, *args, **kwargs):
        return self.command(*self.kubectl, *args, **kwargs)

    def apply(self, *resources):
        self.k("apply", "-f", "-", input=json.dumps({"apiVersion": "v1", "kind": "List",
                                                      "items": resources}))

    def in_namespace(self, *args, **kwargs):
        return self.k(*self.ns, *args, **kwargs)

    def wait_for_nodes(self, count, *, training=False):
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            nodes = json.loads(self.k("get", "nodes", "-o", "json"))["items"]
            ready = {node["metadata"]["name"] for node in nodes
                     if any(c["type"] == "Ready" and c["status"] == "True"
                            for c in node["status"].get("conditions", []))}
            if len(ready) == len(nodes) == count:
                if training:
                    self.plugin_capabilities = training_capabilities(nodes)
                return sorted(ready)
            time.sleep(1)
        raise RuntimeError(f"expected {count} ready nodes, got {ready}")

    def verify_leader(self):
        state = json.loads(self.k("get", "--raw", LEADERS))
        leaders = [server["addr"] for server in state["servers"] if server["leader"]]
        if leaders != ["192.168.77.52:6443"] or sum(s["voter"] for s in state["servers"]) != 3:
            raise RuntimeError(f"expected pgo1 to lead a three-server cluster, got {leaders}")

    def pss(self, pid=None):
        raw = self.command("sudo", "cat", f"/proc/{self.pid if pid is None else pid}/smaps_rollup")
        fields = {}
        for line in raw.splitlines():
            name, _, value = line.partition(":")
            if name in ("Pss", "Pss_Anon", "Pss_File", "Pss_Shmem"):
                fields[name] = int(value.split()[0])
        return fields

    def shim_memory(self, count):
        processes = self.command("sudo", "cat", "/sys/fs/cgroup/litek8s/shims/cgroup.procs")
        pids = sorted({int(pid) for pid in processes.split()})
        if len(pids) != count:
            raise RuntimeError(f"expected {count} shims, found {len(pids)}")
        snapshots = []
        monitor = self.directory / "litek8s-shim"
        proof = {}
        if monitor.is_file():
            proof["shim_sha256"] = hashlib.sha256(monitor.read_bytes()).hexdigest()
        for pid in pids:
            args = self.command("sudo", "cat", f"/proc/{pid}/cmdline").rstrip("\0").split("\0")
            if args[1:2] != ["crun-shim"] or "--bundle" not in args:
                raise RuntimeError(f"process {pid} in the shim cgroup is not a crun shim")
            bundle = pathlib.Path(args[args.index("--bundle") + 1])
            if not bundle.is_relative_to(self.directory / "node"):
                raise RuntimeError(f"process {pid} belongs to another workload")
            if proof:
                # Compare inode identity without faulting executable pages into the monitor.
                self.command("sudo", "test", f"/proc/{pid}/exe", "-ef", str(monitor))
            snapshots.append(self.pss(pid))
        return {"count": count, **proof, **{field: sum(row[field] for row in snapshots)
                                  for field in ("Pss", "Pss_File", "Pss_Anon", "Pss_Shmem")}}

    def unit_cgroup(self):
        group = self.command("systemctl", "show", "-p", "ControlGroup", "--value", self.unit).strip()
        if not group.startswith("/"):
            raise RuntimeError(f"missing systemd cgroup for {self.unit}")
        return pathlib.Path("/sys/fs/cgroup", group.lstrip("/"))

    def latency(self, batch_size=0, expected_items=None):
        config = json.loads(self.k("config", "view", "--minify", "--raw", "-o", "json"))
        cluster = config["clusters"][0]["cluster"]
        user = config["users"][0]["user"]
        context = ssl.create_default_context(
            cadata=base64.b64decode(cluster["certificate-authority-data"]).decode())
        cert = self.directory / "client.crt"
        key = self.directory / "client.key"
        for path, data in [(cert, user["client-certificate-data"]), (key, user["client-key-data"])]:
            path.touch(mode=0o600, exist_ok=False)
            path.write_bytes(base64.b64decode(data))
        context.load_cert_chain(cert, key)
        cert.unlink()
        key.unlink()
        api = urllib.parse.urlsplit(cluster["server"])
        samples = []
        warmups = 20
        paced = warmups + self.list_samples
        batch = {}
        if batch_size:
            group = self.unit_cgroup()
        with contextlib.closing(http.client.HTTPSConnection(api.hostname, api.port, context=context,
                                                              timeout=5)) as connection:
            for index in range(paced + batch_size):
                if index == paced:
                    cpu_start = server_cpu_usec(group, self.pid)
                    batch_start = time.monotonic_ns()
                start = time.monotonic_ns()
                connection.request("GET", PODS)
                response = connection.getresponse()
                data = response.read()
                elapsed = (time.monotonic_ns() - start) / 1_000_000
                if response.status != 200 or not (items := json.loads(data)["items"]):
                    raise RuntimeError(f"unexpected Pod LIST response: HTTP {response.status}")
                if expected_items is not None and len(items) != expected_items:
                    raise RuntimeError(f"expected {expected_items} Pods, got {len(items)}")
                if warmups <= index < paced:
                    samples.append(elapsed)
                if index < paced:
                    time.sleep(0.01)
            if batch_size:
                batch = {"batch_requests": batch_size, "batch_ms": (time.monotonic_ns() - batch_start) / 1e6,
                         "batch_cpu_usec": server_cpu_usec(group, self.pid) - cpu_start}
        result = {"samples": len(samples), "p50_ms": statistics.median(samples),
                  "p99_ms": sorted(samples)[math.ceil(0.99 * len(samples)) - 1], **batch}
        if self.list_samples != DEFAULT_LIST_SAMPLES:
            result["paced_ms"] = samples
        return result

    def failover(self):
        self.verify_leader()
        ack = json.loads(self.in_namespace("create", "configmap", "recovery", "--from-literal=before=ok",
                                          "-o", "json"))
        revision = ack["metadata"]["resourceVersion"]
        peer = [*self.ns, PEER, TLS_NAME]
        self.k(*peer, "get", "configmap", "recovery")
        start = time.monotonic()
        self.command("sudo", "systemctl", "kill", "--kill-whom=main", "--signal=KILL", self.unit)
        try:
            while time.monotonic() - start < 45:
                try:
                    updated = json.loads(self.k(*peer, "--request-timeout=2s", "patch", "configmap",
                                                "recovery", "--type=merge", "-p",
                                                '{"data":{"after":"ok"}}', "-o", "json", timeout=5))
                    break
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                    time.sleep(0.2)
            else:
                raise RuntimeError("no successful write after leader failure")
            elapsed = (time.monotonic() - start) * 1000
            if updated["metadata"]["uid"] != ack["metadata"]["uid"] or updated["data"]["before"] != "ok":
                raise RuntimeError("acknowledged write did not survive leader failure")
            path = (f"/api/v1/namespaces/{NAMESPACE}/configmaps?watch=true&timeoutSeconds=3"
                    f"&fieldSelector=metadata.name%3Drecovery&resourceVersion={revision}")
            messages = self.k(*peer, "--request-timeout=8s", "get", "--raw", path)
            events = [json.loads(line) for line in messages.splitlines() if line]
            if not any(event["type"] == "MODIFIED" and event["object"]["data"].get("after") == "ok"
                       for event in events):
                raise RuntimeError("watch did not resume from its pre-failure resource version")
            return elapsed
        finally:
            self.command("sudo", "systemctl", "start", self.unit)
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                try:
                    self.k("--request-timeout=2s", "get", "--raw", "/readyz", timeout=5)
                    # The API can be ready before the local agent reconnects.
                    self.in_namespace("--request-timeout=2s", "logs", "probe", "--tail=1", timeout=5)
                    break
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                    time.sleep(0.5)
            else:
                raise RuntimeError("the original leader did not restore its API and probe log stream")

    def probe_logs(self, since=None):
        if since is None:
            return self.in_namespace("logs", "probe").splitlines()
        # Both this process and the probe's crun log writer run on pgo1.
        # A restart can replace the log, so a pre-crash line count is not a cursor.
        lines = self.in_namespace("logs", "probe", "--timestamps=true").splitlines()
        replies = []
        for line in lines:
            stamp, reply = line.split(" ", 1)
            # Python 3.9 accepts microseconds, while crun emits nanoseconds.
            stamp = re.sub(r"(\.\d{6})\d+", r"\1", stamp)
            if datetime.fromisoformat(stamp.replace("Z", "+00:00")) >= since:
                replies.append(reply)
        return replies

    def wait_for_service(self, version, replicas, *, since=None):
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            pods = json.loads(self.in_namespace("get", "pods", "-l", "app=web", "-o", "json"))["items"]
            expected = {pod["metadata"]["name"] for pod in pods if not pod["metadata"].get("deletionTimestamp")}
            messages = [line.split() for line in self.probe_logs(since)]
            slices = json.loads(self.in_namespace("get", "endpointslices", "-l",
                                                  "kubernetes.io/service-name=web", "-o", "json"))["items"]
            ready = {endpoint["targetRef"]["name"] for item in slices for endpoint in item["endpoints"]
                     if endpoint.get("conditions", {}).get("ready")}
            missing, errors, converged = {}, {}, {}
            for route in SERVICE_ROUTES:
                replies = [reply[1:] for reply in messages if reply and reply[0] == route]
                missing[route] = expected - {reply[1] for reply in replies
                                            if len(reply) == 2 and reply[0] == version}
                errors[route] = replies.count(["error"])
                recent = replies[-8:]
                converged[route] = len(recent) == 8 and all(
                    len(reply) == 2 and reply[0] == version and reply[1] in expected for reply in recent)
            if len(expected) == replicas and ready == expected and not any(missing.values()) and all(converged.values()):
                return sorted(expected)
            time.sleep(0.5)
        raise RuntimeError(f"{version} Service traffic did not converge: "
                           f"ready={sorted(ready)}, missing={missing}, errors={errors}, converged={converged}")


def cpu_usec(group):
    counters = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
    return int(counters["usage_usec"])


def server_cpu_usec(group, pid):
    if (group / "cgroup.procs").read_text().split() != [str(pid)]:
        raise RuntimeError("expected only the measured server in the LIST cgroup")
    return cpu_usec(group)


def service_errors(lines):
    return sum(line.endswith(" error") for line in lines)


def object_(kind, name, spec=None, **metadata):
    api_version = "apps/v1" if kind == "Deployment" else "v1"
    result = {"apiVersion": api_version, "kind": kind, "metadata": {"name": name, **metadata}}
    if spec is not None:
        result["spec"] = spec
    return result


def timed(action):
    start = time.monotonic()
    action()
    return (time.monotonic() - start) * 1000


def exercise_shims(work, node):
    def launch(start, stop):
        work.apply(*(object_("Pod", f"shim-{n}", {
            "nodeName": node,
            "restartPolicy": "Never",
            "terminationGracePeriodSeconds": 2,
            "containers": [{
                "name": "log-writer", "image": IMAGE, "imagePullPolicy": "Never",
                "command": ["sh", "-c",
                            "trap 'exit 0' TERM; while :; do echo shim-stdout; "
                            "echo shim-stderr >&2; sleep 1; done"],
            }],
        }, namespace=NAMESPACE) for n in range(start, stop)))
        work.in_namespace("wait", "--for=condition=Ready", "pods", "--all", "--timeout=60s")
        for n in range(start, stop):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                lines = work.in_namespace("logs", f"shim-{n}", "--tail=4").splitlines()
                if {"shim-stdout", "shim-stderr"} <= set(lines):
                    break
                time.sleep(0.2)
            else:
                raise RuntimeError(f"shim-{n} logs did not contain both output streams")

    launch(0, 1)
    one = work.shim_memory(1)
    launch(1, 8)
    return {"shims": {"one": one, "eight": work.shim_memory(8)}}


def capacity(work):
    """Measure one warm node at fixed Pod counts and after deletion."""
    server = work.unit_cgroup()
    shims = pathlib.Path("/sys/fs/cgroup/litek8s/shims")
    samples = []
    previous = 0
    for count in (1, 5, 20):
        started = time.monotonic()
        work.apply(*(object_("Pod", f"idle-{n}", {
            "terminationGracePeriodSeconds": 1,
            "containers": [{"name": "idle", "image": IMAGE, "imagePullPolicy": "Never",
                            "command": ["sleep", "900"]}],
        }, namespace=NAMESPACE, labels={"app": "web"}) for n in range(previous, count)))
        work.in_namespace("wait", "--for=condition=Ready", "pods", "--all", "--timeout=75s")
        ready_ms = (time.monotonic() - started) * 1000
        previous = count
        time.sleep(3)
        before = work.shim_memory(count)
        started = time.monotonic()
        server_before = server_cpu_usec(server, work.pid)
        shims_before = cpu_usec(shims)
        time.sleep(15)
        shims_delta = cpu_usec(shims) - shims_before
        server_delta = server_cpu_usec(server, work.pid) - server_before
        duration = time.monotonic() - started
        after = work.shim_memory(count)
        if before.get("shim_sha256") != after.get("shim_sha256") or not after.get("shim_sha256"):
            raise RuntimeError("capacity requires the same standalone monitor throughout")
        if min(server_delta, shims_delta) < 0:
            raise RuntimeError("CPU counter reset during idle window")
        samples.append(dict(pods=count, ready_ms=ready_ms, idle_s=duration,
                            server_cpu_us=server_delta, shim_cpu_us=shims_delta, server=work.pss(),
                            shims=after, cgroup_bytes=int((server / "memory.current").read_text()),
                            list_pods=work.latency(work.list_batch or 1000, expected_items=count)))
    work.in_namespace("delete", "pods", "--all", "--timeout=75s")
    time.sleep(15)
    work.shim_memory(0)
    if json.loads(work.in_namespace("get", "pods", "-o", "json"))["items"]:
        raise RuntimeError("Pods remained after deletion")
    return {"steps": samples, "after_delete": work.pss()}


def install_training_policy(work):
    api_version = "admissionregistration.k8s.io/v1"
    work.apply(
        {
            "apiVersion": api_version,
            "kind": "MutatingAdmissionPolicy",
            "metadata": {"name": NAMESPACE},
            "spec": {
                "failurePolicy": "Fail",
                "reinvocationPolicy": "Never",
                "matchConstraints": {"resourceRules": [{
                    "apiGroups": ["apps"], "apiVersions": ["v1"],
                    "operations": ["CREATE"], "resources": ["deployments"],
                }]},
                "matchConditions": [{
                    "name": "training-workload",
                    "expression": f"request.namespace == '{NAMESPACE}' && object.metadata.name == 'web'",
                }],
                "mutations": [{
                    "patchType": "ApplyConfiguration",
                    "applyConfiguration": {"expression":
                        "Object{metadata: Object.metadata{annotations: {'litek8s.dev/pgo-mutated': 'true'}}}"},
                }],
            },
        },
        {
            "apiVersion": api_version,
            "kind": "MutatingAdmissionPolicyBinding",
            "metadata": {"name": NAMESPACE},
            "spec": {"policyName": NAMESPACE},
        },
    )


def train_resize(work, pods):
    resized = []
    resources = {"requests": {"cpu": "25m"}, "limits": {"cpu": "100m"}}
    patch = json.dumps({"spec": {"containers": [{"name": "web", "resources": resources}]}})
    for pod in pods:
        name = "pod/" + pod["metadata"]["name"]
        work.in_namespace("patch", name, "--subresource=resize", "--type=strategic", "-p", patch)
        work.in_namespace("wait", name, "--timeout=60s",
                          "--for=jsonpath={.status.containerStatuses[0].resources.requests.cpu}=25m")
        resized.append(name)
    return resized


def train_autoscaling(work, desired_replicas):
    integrations = json.loads(work.k("get", "--raw", "/litek8s/v1/integrations"))
    if integrations.get("hpaController") != "builtin":
        raise RuntimeError("PGO training requires the built-in HPA controller")
    hpa = {
        "apiVersion": "autoscaling/v2",
        "kind": "HorizontalPodAutoscaler",
        "metadata": {"name": "web", "namespace": NAMESPACE},
        "spec": {
            "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "web"},
            "minReplicas": desired_replicas - 1,
            "maxReplicas": desired_replicas,
            "metrics": [{
                "type": "Resource",
                "resource": {
                    "name": "memory",
                    # Even the idle web container exceeds this working set.
                    "target": {"type": "AverageValue", "averageValue": "1Ki"},
                },
            }],
        },
    }
    work.apply(hpa)
    work.in_namespace("wait", "hpa/web", "--timeout=120s",
                      f"--for=jsonpath={{.status.desiredReplicas}}={desired_replicas}", timeout=125)
    status = json.loads(work.in_namespace("get", "hpa/web", "-o", "json"))["status"]
    if not status.get("lastScaleTime") or not any(
        metric.get("resource", {}).get("name") == "memory"
        for metric in status.get("currentMetrics", [])
    ):
        raise RuntimeError(f"HPA did not scale from Pod memory metrics: {status}")
    return status


def exercise(work, stage, topology, tag, nodes):
    count = max(2, len(nodes))
    if stage == "warm":
        work.apply(*(object_("Pod", node, {"nodeName": node, "restartPolicy": "Never",
                                          "terminationGracePeriodSeconds": 1,
                                          "containers": [{"name": "warm", "image": IMAGE,
                                                          "command": ["sh", "-c", "sleep 120"]}]},
                             namespace=NAMESPACE) for node in nodes))
        work.in_namespace("wait", "--for=condition=Ready", "pods", "--all", "--timeout=90s")
        return {"tag": tag, "stage": stage, "nodes": nodes}
    train_v137 = False
    if stage == "train":
        version = json.loads(work.k("get", "--raw", "/version"))
        train_v137 = int(version["minor"].rstrip("+")) >= 37
    if topology in ("leader", "follower"):
        work.verify_leader()
    time.sleep(8)
    group = work.unit_cgroup()

    started = time.monotonic_ns()
    cpu_before = cpu_usec(group)
    time.sleep(15)
    cpu_after = cpu_usec(group)
    elapsed_ns = time.monotonic_ns() - started
    results = {
        "tag": tag, "stage": stage, "topology": topology, "nodes": nodes,
        "mem_available_kib": int(next(row.split()[1] for row in pathlib.Path("/proc/meminfo").read_text().splitlines()
                                      if row.startswith("MemAvailable:"))),
        "idle_pss_kib": work.pss(),
        "idle_cpu_core_pct": 100_000 * (cpu_after - cpu_before) / elapsed_ns,
        "idle_cgroup_bytes": int((group / "memory.current").read_text()),
    }
    if (startup := work.directory / "startup-us").exists():
        api_us, node_us = map(int, startup.read_text().split())
        results.update(api_ready_ms=api_us / 1000, node_ready_ms=node_us / 1000)
    labels = {"app": "web"}
    web = {"name": "web", "image": IMAGE, "imagePullPolicy": "Never", "ports": [{"containerPort": 8080}],
           "env": [{"name": "VERSION", "value": "v1"},
                   {"name": "POD_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}}],
           "command": ["sh", "-ec", 'mkdir -p /www; printf "%s %s\\n" "$VERSION" "$POD_NAME" >/www/index.html; '
                                    "exec httpd -f -p 8080 -h /www"],
           "readinessProbe": {"httpGet": {"path": "/", "port": 8080}, "periodSeconds": 1}}
    if train_v137:
        web["resources"] = {"requests": {"cpu": "10m"}}
    deployment = object_("Deployment", "web", {"replicas": count, "selector": {"matchLabels": labels},
                         "strategy": {"type": "RollingUpdate",
                                      "rollingUpdate": {"maxSurge": 1, "maxUnavailable": 0}},
                         "template": {"metadata": {"labels": labels}, "spec": {
                             "terminationGracePeriodSeconds": 1, "containers": [web]}}},
                         namespace=NAMESPACE)
    service = object_("Service", "web", {"selector": labels, "ports": [{"port": 80, "targetPort": 8080}]},
                      namespace=NAMESPACE)
    samples = []
    stop = threading.Event()

    def sample():
        while not stop.is_set():
            samples.append(work.pss())
            stop.wait(0.5)

    def wait_rollout():
        work.in_namespace("rollout", "status", "deployment/web", "--timeout=90s")

    def deploy():
        work.apply(service, deployment)
        wait_rollout()

    thread = threading.Thread(target=sample)
    thread.start()
    try:
        if train_v137:
            install_training_policy(work)
        results["deploy_ms"] = timed(deploy)
        if train_v137:
            admitted = json.loads(work.in_namespace("get", "deployment/web", "-o", "json"))
            if admitted["metadata"].get("annotations", {}).get("litek8s.dev/pgo-mutated") != "true":
                raise RuntimeError("training policy did not mutate the Deployment")
        cluster_ip = work.in_namespace("get", "service", "web", "-o", "jsonpath={.spec.clusterIP}")
        prober = {
            "name": "probe", "image": IMAGE, "imagePullPolicy": "Never",
            "env": [{"name": "SERVICE_NAME", "value": SERVICE_NAME},
                    {"name": "SERVICE_IP", "value": cluster_ip}],
            "command": ["sh", "-c", r"""
probe_loop() {
    while :; do
        if reply=$(wget -T 1 -qO- "http://$2/"); then
            printf '%s %s\n' "$1" "$reply"
        else
            printf '%s error\n' "$1"
        fi
        sleep 0.1
    done
}
probe_loop dns "$SERVICE_NAME" &
probe_loop cluster-ip "$SERVICE_IP" &
wait
"""],
        }
        probe_node = "pgo2" if topology == "worker" else nodes[0]
        work.apply(object_("Pod", "probe", {"nodeName": probe_node, "containers": [prober],
                                            "terminationGracePeriodSeconds": 1}, namespace=NAMESPACE))
        work.in_namespace("wait", "--for=condition=Ready", "pod/probe", "--timeout=60s")
        results["initial_endpoints"] = work.wait_for_service("v1", count)
        pods = json.loads(work.in_namespace("get", "pods", "-l", "app=web", "-o", "json"))["items"]
        if {pod["spec"].get("nodeName") for pod in pods} != set(nodes):
            raise RuntimeError("initial Service backends did not span all nodes")
        if train_v137:
            results["admission_policy"] = NAMESPACE
            results["resized_pods"] = train_resize(work, pods)
        if topology != "worker":
            results["list_pods"] = work.latency(work.list_batch)

        def upgrade():
            work.in_namespace("set", "env", "deployment/web", "VERSION=v2")
            wait_rollout()

        results["rollout_ms"] = timed(upgrade)
        results["upgraded_endpoints"] = work.wait_for_service("v2", count)
        scale_started = time.monotonic()
        if train_v137:
            results["autoscaler_status"] = train_autoscaling(work, count + 1)
        else:
            work.in_namespace("scale", "deployment/web", f"--replicas={count + 1}")
        wait_rollout()
        endpoints = work.wait_for_service("v2", count + 1)
        results["scale_ms"] = (time.monotonic() - scale_started) * 1000

        def recover():
            work.in_namespace("delete", f"pod/{endpoints[0]}", "--wait=true")
            recovered = work.wait_for_service("v2", count + 1)
            if endpoints[0] in recovered:
                raise RuntimeError(f"expected a replacement endpoint, got {recovered}")

        results["pod_recovery_ms"] = timed(recover)
        logs = work.in_namespace("logs", "probe").splitlines()
        results["service_requests"] = len(logs)
        results["service_errors"] = service_errors(logs)
    finally:
        stop.set()
        thread.join()
    results["settled_pss_kib"] = work.pss()
    results["peak_pss_kib"] = max([*samples, results["settled_pss_kib"]], key=lambda s: s["Pss"])
    results["peak_cgroup_bytes"] = int((group / "memory.peak").read_text())
    events = json.loads(work.in_namespace("get", "events", "-o", "json"))["items"]
    if any(event.get("reason") == "Pulling" for event in events):
        raise RuntimeError("a workload image pull entered the benchmark; warm the cache before measuring")
    if topology in ("leader", "follower"):
        work.verify_leader()
    if topology == "leader" and stage != "train":
        probe_id = ("get", "pod", "probe", "-o", "jsonpath={.status.containerStatuses[0].containerID}")
        before_id = work.in_namespace(*probe_id)
        recovery_start = datetime.now(timezone.utc)
        results["leader_failover_ms"] = work.failover()
        work.wait_for_service("v2", count + 1, since=recovery_start)
        after = work.probe_logs(recovery_start)
        after_id = work.in_namespace(*probe_id)
        if not before_id or not after_id:
            raise RuntimeError("missing probe container identity during recovery")
        results["failover_probe_restarted"] = before_id != after_id
        results["failover_service_requests"] = len(after)
        results["failover_service_errors"] = service_errors(after)
        if len(after) == results["failover_service_errors"]:
            raise RuntimeError("Service probe recorded no successful request during recovery")
    return results


def training_capabilities(nodes):
    """Check what each agent negotiated, including the unmeasured peers."""
    observed = {}
    for node in nodes:
        name = node["metadata"]["name"]
        annotations = node["metadata"].get("annotations", {})
        raw = annotations.get("litek8s.dev/plugin-capabilities")
        policy = annotations.get("litek8s.dev/plugin-policy")
        try:
            enabled = json.loads(raw)
        except (TypeError, ValueError) as error:
            raise RuntimeError(f"{name}: invalid or missing plugin capabilities {raw!r}") from error
        if (policy != "configured" or not isinstance(enabled, dict)
                or not all(enabled.get(key) is True for key in ("csi", "dra", "devicePlugins"))):
            raise RuntimeError(f"{name}: expected CSI, DRA and device plugins, got {enabled!r}, policy {policy!r}")
        observed[name] = enabled
    return observed


def main():
    directory, kubectl, unit, stage, topology, tag, *extra = sys.argv[1:]
    list_batch = int(extra[0]) if extra else 0
    if not 0 <= list_batch <= 100_000:
        raise ValueError("expected an optional Pod LIST batch size between 0 and 100000")
    list_samples = int(extra[1]) if len(extra) > 1 else DEFAULT_LIST_SAMPLES
    if len(extra) > 2 or not DEFAULT_LIST_SAMPLES <= list_samples <= 10_000:
        raise ValueError("expected 200 to 10000 paced Pod LIST samples")
    work = Workload(directory, kubectl, unit, topology, list_batch, list_samples)
    verify_binary = list_batch or list_samples != DEFAULT_LIST_SAMPLES or topology == "capacity"
    if verify_binary:
        work.command("sudo", "test", f"/proc/{work.pid}/exe", "-ef", work.directory / "litek8s")
    expected_nodes = {
        "shim": ["pgo1"], "worker": ["pgo1", "pgo2"], "single": ["pgo1"], "capacity": ["pgo1"],
        "leader": ["pgo1", "pgo2", "pgo3"], "follower": ["pgo1", "pgo2", "pgo3"],
    }
    nodes = work.wait_for_nodes(len(expected_nodes[topology]), training=stage == "train")
    if nodes != expected_nodes[topology]:
        raise RuntimeError(f"unexpected Kubernetes Nodes for {topology}: {nodes}")
    work.k("create", "namespace", NAMESPACE)
    try:
        if topology == "capacity":
            result = {"tag": tag, "stage": stage, "topology": topology, "nodes": nodes, **capacity(work)}
        elif topology == "shim" and stage != "warm":
            result = {"tag": tag, "stage": stage, "topology": topology, "nodes": nodes, **exercise_shims(work, nodes[0])}
        else:
            result = exercise(work, stage, topology, tag, nodes)
    finally:
        work.in_namespace("delete", "deployments", "--all", "--cascade=foreground", "--timeout=90s")
        work.in_namespace("delete", "pods", "--all", "--timeout=90s")
        work.k("delete", "namespace", NAMESPACE, "--timeout=90s")
    if stage == "train":
        result["plugin_capabilities"] = work.plugin_capabilities
    if verify_binary:
        result["binary_sha256"] = work.command("sha256sum", work.directory / "litek8s").split()[0]
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
