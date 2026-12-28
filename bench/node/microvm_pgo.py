#!/usr/bin/env python3
"""Run a matched Pod lifecycle on the disposable PGO KVM fixture."""

import argparse
from bisect import bisect_left, bisect_right
from contextlib import closing
import fcntl
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import platform
import re
import socket
import stat
import statistics
import struct
import threading
import time
import uuid

from pgo_workload import IMAGE, NAMESPACE, Workload, object_

RUNTIME_CGROUP = Path("/sys/fs/cgroup/litek8s")
CGROUPS = RUNTIME_CGROUP / "microvms"
VMS = Path("/run/litek8s/microvm")
LABEL = "litek8s.dev.node-restriction.kubernetes.io/microvm"
NODE = "pgo1"
GUEST_PROTOCOL_VERSION = 2
VMM_PROTOCOL_VERSION = 1
MAX_RESPONSE = 4096
KVM_GET_API_VERSION = 0xAE00
KVM_CREATE_VM = 0xAE01
APP = "vm-web"
REVISION = "benchmark-revision"
MIN_READY_SECONDS = 3
ROLLING_UPDATE = {"maxSurge": 1, "maxUnavailable": 0}


def check_kvm():
    if platform.machine() != "x86_64":
        raise RuntimeError("the microVM PGO fixture requires Linux amd64 KVM")
    with open("/dev/kvm", "r+b", buffering=0) as kvm:
        if not stat.S_ISCHR(os.fstat(kvm.fileno()).st_mode) or fcntl.ioctl(kvm, KVM_GET_API_VERSION, 0) != 12:
            raise RuntimeError("unsupported KVM API version")
        os.close(fcntl.ioctl(kvm, KVM_CREATE_VM, 0))


def boot_uuid(value):
    if not isinstance(value, str) or str(uuid.UUID(value)) != value:
        raise RuntimeError(f"invalid guest boot ID {value!r}")
    return value


def exact(stream, count):
    data = stream.read(count)
    if len(data) != count:
        raise RuntimeError("incomplete microVM guest reply")
    return data


def control(path, command, *, vsock=False):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.connect(os.fspath(path))
        with client.makefile("rb") as stream:
            if vsock:
                client.sendall(b"CONNECT 1025\n")
                if not re.fullmatch(rb"OK [0-9]+\n", stream.readline(64)):
                    raise RuntimeError("Dragonball refused the guest vsock connection")
                payload = json.dumps({"type": command, "version": GUEST_PROTOCOL_VERSION}).encode()
                client.sendall(struct.pack("!IBI", len(payload) + 5, 0, 0) + payload)
                size, = struct.unpack("!I", exact(stream, 4))
                if not 5 <= size <= MAX_RESPONSE:
                    raise RuntimeError(f"invalid microVM control reply size {size}")
                body = exact(stream, size)
                if body[:5] != b"\0" * 5:
                    raise RuntimeError("expected a control reply on stream zero")
                reply = json.loads(body[5:])
            else:
                client.sendall(command.encode() + b"\n")
                reply = json.loads(stream.readline(MAX_RESPONSE))
    if not isinstance(reply, dict) or "error" in reply or reply.get("type") == "error":
        raise RuntimeError(f"microVM control request {command} failed: {reply}")
    return reply


class VmmProfiles:
    """Pin each jail's raw counter file until the helper has exited."""

    def __init__(self, name):
        if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]*\.profraw", name):
            raise ValueError("expected one VMM profile basename")
        self.name = name
        self.files = {}

    def pin(self, generation, sockdir):
        if generation not in self.files:
            # O_EXCL avoids following or truncating an existing jail entry.
            fd = os.open(sockdir / self.name, os.O_CREAT | os.O_EXCL | os.O_RDONLY, 0o600)
            self.files[generation] = os.fdopen(fd, "rb")

    def collect(self, generations, destination):
        if set(self.files) != generations:
            raise RuntimeError("VMM profiles do not match verified generations")
        destination.mkdir(mode=0o700)
        receipts = {}
        for generation, stream in self.files.items():
            with stream:
                data = stream.read()
            if not data:
                raise RuntimeError(f"empty VMM profile for {generation}")
            (destination / f"{generation}.profraw").write_bytes(data)
            receipts[generation] = hashlib.sha256(data).hexdigest()
        return receipts


def record_for(work, pod):
    statuses = pod["status"].get("containerStatuses", [])
    identity = re.fullmatch(r"microvm://vm-([0-9a-f]{32})\.([0-9a-f]{32})", statuses[0].get("containerID", "")) if len(statuses) == 1 else None
    if not identity:
        raise RuntimeError(f"{pod['metadata']['name']} did not run under microvm://")
    pod_uid = pod["metadata"]["uid"]
    sandbox = json.loads((work.directory / "node/microvm" / f"{identity[1]}.json").read_bytes())
    if (sandbox["id"] != identity[1] or identity[2] not in sandbox["attempts"]
            or sandbox["phase"] != "Ready" or sandbox["pod_uid"] != pod_uid):
        raise RuntimeError(f"microVM sandbox and container ownership do not match Pod {pod_uid}")
    generation = (sandbox.get("shared") or {}).get("generation", sandbox["id"])
    if not re.fullmatch(r"[0-9a-f]{32}", generation):
        raise RuntimeError(f"invalid microVM generation {generation!r}")
    sockdir = VMS / generation
    status = control(sockdir / "control.sock", "status")
    if status.get("version") != VMM_PROTOCOL_VERSION or status.get("state") != "running":
        raise RuntimeError(f"microVM VMM is not running: {status}")
    pid = int(status["pid"])
    if pid <= 1:
        raise RuntimeError(f"invalid microVM launcher PID {pid}")
    handles = []
    for path in Path(f"/proc/{pid}/fd").iterdir():
        try:
            handles.append(os.readlink(path))
        except FileNotFoundError:
            continue
    if not any(re.fullmatch(r"anon_inode:\[?kvm-vm\]?", handle) for handle in handles):
        raise RuntimeError(f"microVM VMM process {pid} has no KVM VM descriptor")
    if work.vmm_profiles:
        work.vmm_profiles.pin(generation, sockdir)
    greeting = control(sockdir / "vsock.sock", "hello", vsock=True)
    boot = boot_uuid(greeting.get("boot_id"))
    if (greeting.get("version") != GUEST_PROTOCOL_VERSION or greeting.get("type") != "ready"
            or boot != sandbox["boot_id"] or boot == Path("/proc/sys/kernel/random/boot_id").read_text().strip()):
        raise RuntimeError("microVM guest hello did not match the recorded guest boot")
    return {"boot_id": boot, "vm_id": generation, "sandbox_id": sandbox["id"], "pod_uid": pod_uid,
            "container_id": statuses[0]["containerID"], "vmm_revision": status["vmm_revision"],
            "release": greeting["release"], "pid": pid, "kvm_vm_fd": True}


def usage(path):
    cpu = dict(row.split() for row in (path / "cpu.stat").read_text().splitlines())
    counters = dict(row.split() for row in (path / "memory.stat").read_text().splitlines())
    return {"working_set_bytes": max(0, int((path / "memory.current").read_text()) - int(counters["inactive_file"])),
            "cpu_usec": int(cpu["usage_usec"])}


def optional_usage(path):
    return usage(path) if path.exists() else {"working_set_bytes": 0, "cpu_usec": 0}


def guest_memory(vm_id):
    counters = control(VMS / vm_id / "vsock.sock", "guest_stats", vsock=True)
    if counters.get("type") != "guest_stats":
        raise RuntimeError(f"missing guest process measurements for VM {vm_id}")
    for role in ("supervisor", "service"):
        for key in ("pss_kib", "pss_anon_kib", "pss_file_kib", "pss_shmem_kib"):
            value = counters.get(role, {}).get(key)
            if type(value) is not int or value < 0:
                raise RuntimeError(f"invalid guest measurement {role}.{key} for VM {vm_id}")
    return counters


def sample(work, vms):
    agent_cgroup = work.unit_cgroup()
    if agent_cgroup.is_relative_to(RUNTIME_CGROUP) or RUNTIME_CGROUP.is_relative_to(agent_cgroup):
        raise RuntimeError("benchmark agent and workload cgroups must be disjoint")
    runtime = optional_usage(RUNTIME_CGROUP)
    return {
        "monotonic_ns": time.monotonic_ns(),
        "host_agent_pss_kib": work.pss(),
        "host_agent_cgroup": usage(agent_cgroup),
        "host_runtime_cgroup": runtime,
        "vms": {
            row["vm_id"]: {
                "host_vmm_pss_kib": work.pss(row["pid"]),
                "host_vmm_cgroup": usage(CGROUPS / row["vm_id"]),
                "guest_pss_kib": guest_memory(row["vm_id"]),
            } for row in vms
        },
    }


def sha256(path):
    with path.open("rb") as file:
        digest = hashlib.sha256()
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def readiness(work, names):
    started = time.monotonic()
    observed = {}
    # The agent serializes cold boots and limits each guest to four minutes.
    while len(observed) < len(names) and time.monotonic() < started + 60 + 240 * len(names):
        pods = json.loads(work.in_namespace("get", "pods", "-o", "json", timeout=8))["items"]
        elapsed_ms = (time.monotonic() - started) * 1000
        for pod in pods:
            name = pod["metadata"]["name"]
            if name not in names or name in observed:
                continue
            if pod_ready(pod):
                observed[name] = (pod, elapsed_ms)
        if len(observed) < len(names):
            time.sleep(0.2)
    if set(observed) != set(names):
        raise RuntimeError(f"Pods failed to become ready: {sorted(set(names) - set(observed))}")
    return observed


def pod_ready(pod):
    return any(c["type"] == "Ready" and c["status"] == "True" for c in pod.get("status", {}).get("conditions", []))


def pod_evidence(work, args, pods):
    if args.runtime != "crun":
        rows = [record_for(work, pods[name][0]) for name in pods]
        expected = args.replicas if args.runtime == "dedicated" else 1
        if len({row["boot_id"] for row in rows}) != expected or len({row["pid"] for row in rows}) != expected:
            raise RuntimeError(f"expected {expected} distinct running microVMs for {args.runtime}")
        if len({row["sandbox_id"] for row in rows}) != args.replicas:
            raise RuntimeError("each microVM Pod must own a distinct sandbox")
        return rows

    for pod, _ in pods.values():
        statuses = pod["status"].get("containerStatuses", [])
        if len(statuses) != 1 or not statuses[0].get("containerID", "").startswith("crun://"):
            raise RuntimeError("the default profile did not run under crun://")
    if active_vms():
        raise RuntimeError("a VMM process was running in the crun-only trial")
    return []


def active_vms():
    names = []
    for path in CGROUPS.glob("*/cgroup.procs"):
        try:
            if path.read_text().split():
                names.append(path.parent.name)
        except FileNotFoundError:
            # A departing VMM may remove its cgroup during rollout.
            continue
    return sorted(names)


def idle_and_loaded(work, names, vms):
    time.sleep(8)
    idle_start = sample(work, vms)
    time.sleep(15)
    idle = sample(work, vms)
    loaded = []
    for round_no in range(4):
        for name in names:
            output = work.in_namespace("exec", name, "--", "sh", "-c", "printf guest-exec")
            if output != "guest-exec":
                raise RuntimeError(f"unexpected exec output from {name}")
            if round_no == 0:
                logs = work.in_namespace("logs", name, "--tail=12").splitlines()
                if not {"guest-stdout", "guest-stderr"} <= set(logs):
                    raise RuntimeError(f"{name} did not log both output streams. Retained tail: {logs!r}")
        loaded.append(sample(work, vms))
    return {"idle_start": idle_start, "idle": idle, "loaded": loaded}


def image_pull_events(work, cache):
    events = json.loads(work.in_namespace("get", "events", "-o", "json"))["items"]
    pulls = sum(event.get("reason") == "Pulling" for event in events)
    if cache == "warm" and pulls:
        raise RuntimeError("an image pull entered the warm-cache trial")
    return pulls


def check_cold_store(store):
    # Each cold trial gets a private store. Checking only refs.json would
    # allow an untagged but fully populated layer cache to count as cold.
    if store.is_symlink() or (store.exists() and any(
            path.is_symlink() or not path.is_dir() for path in store.rglob("*"))):
        raise RuntimeError("cold trial requires an empty, private image store")


def pulled_manifest(store, image_ids):
    entry = json.loads((store / "refs.json").read_bytes())["images"][IMAGE]
    digest = entry["manifest"]
    if (entry.get("loaded") or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest)
            or not image_ids or not all(value.endswith("@" + digest) for value in image_ids)):
        raise RuntimeError("cold trial did not pull the running workload image")
    blob = store / "blobs/sha256" / digest[7:]
    if sha256(blob) != digest[7:]:
        raise RuntimeError("cached registry manifest digest mismatch")
    return digest


def provenance(work, args, pods, vms):
    binary = work.directory / "litek8s"
    if not binary.samefile(f"/proc/{work.pid}/exe"):
        raise RuntimeError("running node executable differs from staged PGO binary")
    result = {"binary_sha256": sha256(binary), "binary_bytes": binary.stat().st_size,
              "linux_release": platform.release(), "memory_limit": args.limit, "image": IMAGE,
              "node_cpus": os.cpu_count(),
              "node_mem_total_kib": int(Path("/proc/meminfo").read_text().splitlines()[0].split()[1]),
              "image_ids": sorted({status["imageID"] for pod, _ in pods.values()
                                   for status in pod["status"]["containerStatuses"]})}
    shim = work.directory / "litek8s-shim"
    if shim.is_file():
        result.update({"shim_sha256": sha256(shim), "shim_bytes": shim.stat().st_size})
    if args.runtime == "shared":
        result["shared_class_sha256"] = args.shared_class_sha256
    if vms:
        prefix = Path("/opt/litek8s-pgo") / args.tag
        helper = prefix / "litek8s-microvm-vmm"
        result.update({"helper_sha256": sha256(helper), "helper_bytes": helper.stat().st_size,
                       "boot_asset_bytes": sum(path.stat().st_size for path in (prefix / "assets").iterdir()),
                       "guest_manifest": json.loads((prefix / "assets/manifest.json").read_bytes())})
    return result


def ready_summary(times):
    ready = sorted(times)
    return {"ready_ms": ready, "ready_p50_ms": statistics.median(ready),
            "ready_p95_ms": ready[math.ceil(len(ready) * 0.95) - 1]}


def exercise_training(work, args):
    names = [f"vm-work-{index}" for index in range(args.replicas)]
    resources = []
    policy = "Never" if args.cache == "warm" else "IfNotPresent"
    for name in names:
        spec = {
            "nodeSelector": {"kubernetes.io/hostname": NODE},
            "restartPolicy": "Never",
            "terminationGracePeriodSeconds": 5,
            "automountServiceAccountToken": False,
            "containers": [{"name": "writer", "image": IMAGE, "imagePullPolicy": policy,
                "resources": {"requests": {"cpu": "25m", "memory": "24Mi"}, "limits": {"memory": args.limit}},
                "command": ["sh", "-c", "trap 'echo guest-finished; exit 0' TERM; "
                    "while :; do echo guest-stdout; echo guest-stderr >&2; sleep 1; done"]}],
        }
        if args.runtime != "crun":
            spec["runtimeClassName"] = args.runtime_class
        resources.append(object_("Pod", name, spec, namespace=NAMESPACE))

    baseline = sample(work, [])
    start = time.monotonic()
    work.apply(*resources)
    admitted_ms = (time.monotonic() - start) * 1000
    pods = readiness(work, names)
    rows = pod_evidence(work, args, {name: pods[name] for name in names})
    vms = list({row["vm_id"]: row for row in rows}.values())
    steady = idle_and_loaded(work, names, vms)

    for name in names:
        work.in_namespace("exec", name, "--", "sh", "-c", "kill -TERM 1")
    work.in_namespace("wait", "--for=jsonpath={.status.phase}=Succeeded", "--timeout=60s",
                      *(f"pod/{name}" for name in names))
    for name in names:
        logs = work.in_namespace("logs", name, "--tail=12").splitlines()
        if "guest-finished" not in logs:
            raise RuntimeError(f"{name} did not record a clean workload exit")

    return {"tag": args.tag, "stage": args.stage, "topology": args.topology, "cache": args.cache,
            "replicas": args.replicas, "vm_count": len(vms), "image_pull_events": image_pull_events(work, args.cache),
            "clean_exits": len(names), **ready_summary(admitted_ms + elapsed for _, elapsed in pods.values()),
            "evidence": rows, "provenance": provenance(work, args, pods, vms), "baseline": baseline, **steady}


def deployment(args, revision):
    labels = {"app": APP}
    pod = {
        "nodeSelector": {"kubernetes.io/hostname": NODE},
        "terminationGracePeriodSeconds": 5,
        "automountServiceAccountToken": False,
        "containers": [{
            "name": "web", "image": IMAGE, "imagePullPolicy": "Never" if args.cache == "warm" else "IfNotPresent",
            "resources": {"requests": {"cpu": "25m", "memory": "24Mi"}, "limits": {"memory": args.limit}},
            "ports": [{"containerPort": 8080}],
            "env": [{"name": "REVISION", "value": revision},
                    {"name": "POD_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}}],
            "command": ["sh", "-ec", 'mkdir -p /www; printf "%s %s\\n" "$REVISION" "$POD_NAME" >/www/index.html; '
                        'echo guest-stdout; echo guest-stderr >&2; exec httpd -f -p 8080 -h /www'],
            "readinessProbe": {"httpGet": {"path": "/", "port": 8080}, "periodSeconds": 1},
        }],
    }
    if args.runtime != "crun":
        pod["runtimeClassName"] = args.runtime_class
    return object_("Deployment", APP, {
        "replicas": args.replicas, "selector": {"matchLabels": labels}, "minReadySeconds": MIN_READY_SECONDS,
        "progressDeadlineSeconds": 60 + 240 * args.replicas,
        "strategy": {"type": "RollingUpdate", "rollingUpdate": ROLLING_UPDATE},
        "template": {"metadata": {"labels": {**labels, REVISION: revision}}, "spec": pod},
    }, namespace=NAMESPACE)


def deployment_ready(work, replicas):
    current = json.loads(work.in_namespace("get", f"deployment/{APP}", "-o", "json", timeout=8))
    status = current.get("status", {})
    return (status.get("observedGeneration") == current["metadata"]["generation"]
            and all(status.get(key) == replicas for key in ("replicas", "updatedReplicas", "availableReplicas")))


def await_revision(work, replicas, revision, started_ns, observe=None):
    deadline = started_ns + (60 + 240 * replicas) * 1_000_000_000
    ready_at = {}
    while time.monotonic_ns() < deadline:
        pods = json.loads(work.in_namespace("get", "pods", "-l", f"app={APP}", "-o", "json", timeout=8))["items"]
        live = [pod for pod in pods if not pod["metadata"].get("deletionTimestamp")]
        target = [pod for pod in live if pod["metadata"]["labels"][REVISION] == revision]
        old = [pod for pod in live if pod["metadata"]["labels"][REVISION] != revision]
        ready = [pod for pod in target if pod_ready(pod)]
        elapsed = (time.monotonic_ns() - started_ns) / 1_000_000
        for pod in ready:
            ready_at.setdefault(pod["metadata"]["uid"], elapsed)
        if observe is not None:
            observe(old, target, len(pods) - len(live))
        if len(pods) == len(ready) == replicas and deployment_ready(work, replicas):
            if len(ready_at) != replicas:
                raise RuntimeError(f"Deployment {APP} replaced pods while settling revision {revision}")
            return {pod["metadata"]["name"]: (pod, ready_at[pod["metadata"]["uid"]]) for pod in ready}
        time.sleep(0.2)
    raise RuntimeError(f"Deployment {APP} failed to settle revision {revision}")


def service_request(address):
    started = time.monotonic_ns()
    try:
        with closing(http.client.HTTPConnection(address, port=80, timeout=1)) as client:
            client.request("GET", "/")
            response = client.getresponse()
            body = response.read(256).decode().split()
            if response.status != 200 or len(body) != 2 or body[0] not in ("v1", "v2"):
                raise ValueError(f"unexpected HTTP {response.status} body {body!r}")
            result = {"revision": body[0], "pod": body[1]}
    except (OSError, http.client.HTTPException, ValueError) as error:
        result = {"error": str(error)}
    return {"started_ns": started, "completed_ns": time.monotonic_ns(), **result}


def await_service(address, revision, names):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        request = service_request(address)
        if request.get("revision") == revision and request.get("pod") in names:
            return request
        time.sleep(0.2)
    raise RuntimeError(f"Service {address} did not route to a {revision} Pod: {request}")


def probe_service(address, stop, requests):
    while not stop.is_set():
        requests.append(service_request(address))
        stop.wait(0.2)


def rollout_sample(agent_cgroup, old, replacement, terminating):
    old_ready = [pod["metadata"]["name"] for pod in old if pod_ready(pod)]
    new_ready = [pod["metadata"]["name"] for pod in replacement if pod_ready(pod)]
    return {"monotonic_ns": time.monotonic_ns(), "old_pods": len(old), "replacement_pods": len(replacement),
            "ready_old_pods": old_ready, "ready_replacement_pods": new_ready, "terminating_pods": terminating,
            "host_agent_cgroup": usage(agent_cgroup), "host_runtime_cgroup": optional_usage(RUNTIME_CGROUP),
            # Read the parent to keep CPU charges after departing VMM cgroups disappear.
            "host_vmm_cgroup": optional_usage(CGROUPS), "vm_ids": active_vms()}


def traffic_evidence(requests, started_ns, completed_ns, samples, replicas, initial, replacement):
    results = [request for request in requests
               if started_ns <= request["started_ns"] and request["completed_ns"] <= completed_ns]
    timeline = [sample["monotonic_ns"] for sample in samples]
    success_count = 0
    surge_success = 0
    for request in results:
        names = {"v1": initial, "v2": replacement}.get(request.get("revision"), {})
        if request.get("pod") not in names:
            request.setdefault("error", "response was not from an initial or replacement Pod")
            continue
        success_count += 1
        first = bisect_right(timeline, request["started_ns"]) - 1
        last = bisect_left(timeline, request["completed_ns"])
        if first >= 0 and last < len(samples):
            if all(row["old_pods"] + row["replacement_pods"] > replicas
                   and row["ready_old_pods"] and row["ready_replacement_pods"] for row in samples[first:last + 1]):
                surge_success += 1
    if not surge_success:
        raise RuntimeError("Service did not sustain any successful request during an observed Ready surge")
    return {"requests": len(results), "successes": success_count, "errors": len(results) - success_count,
            "surge_successes": surge_success, "responses": results}


def exercise_comparison(work, args):
    if active_vms():
        raise RuntimeError("expected an empty VMM baseline before the comparison")
    baseline = sample(work, [])
    baseline["host_vmm_cgroup"] = optional_usage(CGROUPS)
    started_ns = time.monotonic_ns()
    service = object_("Service", APP, {"selector": {"app": APP}, "ports": [{"port": 80, "targetPort": 8080}]},
                      namespace=NAMESPACE)
    work.apply(service, deployment(args, "v1"))
    initial = await_revision(work, args.replicas, "v1", started_ns)
    rows = pod_evidence(work, args, initial)
    vms = list({row["vm_id"]: row for row in rows}.values())
    steady = idle_and_loaded(work, initial, vms)
    address = work.in_namespace("get", "service", APP, "-o", "jsonpath={.spec.clusterIP}")
    before_service = await_service(address, "v1", initial)
    agent_cgroup = work.unit_cgroup()
    initial_pods = [pod for pod, _ in initial.values()]
    samples = [rollout_sample(agent_cgroup, initial_pods, [], 0)]
    requests = []
    stop = threading.Event()
    prober = threading.Thread(target=probe_service, args=(address, stop, requests))
    prober.start()
    try:
        rollout_started = time.monotonic_ns()
        work.apply(deployment(args, "v2"))

        def observe(old, replacement, terminating):
            samples.append(rollout_sample(agent_cgroup, old, replacement, terminating))

        final = await_revision(work, args.replicas, "v2", rollout_started, observe)
        observe([], [pod for pod, _ in final.values()], 0)
        rollout_completed = samples[-1]["monotonic_ns"]
        after_service = await_service(address, "v2", final)
    finally:
        stop.set()
        prober.join()

    final_rows = pod_evidence(work, args, final)
    initial_uids = sorted(pod["metadata"]["uid"] for pod, _ in initial.values())
    final_uids = sorted(pod["metadata"]["uid"] for pod, _ in final.values())
    if set(initial_uids) & set(final_uids):
        raise RuntimeError("rollout reused an initial Pod UID")
    if {row["sandbox_id"] for row in rows} & {row["sandbox_id"] for row in final_rows}:
        raise RuntimeError("rollout reused an initial microVM sandbox")
    old_boots = {row["boot_id"] for row in rows}
    new_boots = {row["boot_id"] for row in final_rows}
    peak_vms = max(len(sample["vm_ids"]) for sample in samples)
    if args.runtime == "shared" and (old_boots != new_boots or peak_vms != 1
                                    or {row["vm_id"] for row in rows} != {row["vm_id"] for row in final_rows}):
        raise RuntimeError("shared rollout did not keep a single guest generation and boot")
    if args.runtime == "dedicated" and (old_boots & new_boots or peak_vms < args.replicas + 1):
        raise RuntimeError("dedicated rollout did not surge with a distinct guest per Pod")
    if args.runtime == "crun" and peak_vms != 0:
        raise RuntimeError("a VMM process was running during the crun-only rollout")
    min_ready = min(len(row["ready_old_pods"]) + len(row["ready_replacement_pods"]) for row in samples)
    max_pods = max(row["old_pods"] + row["replacement_pods"] for row in samples)
    if min_ready < args.replicas or max_pods != args.replicas + ROLLING_UPDATE["maxSurge"]:
        raise RuntimeError(f"rollout violated Ready or surge bounds: min Ready {min_ready}, max active {max_pods}")
    traffic = traffic_evidence(requests, rollout_started, rollout_completed, samples, args.replicas, initial, final)
    rollout = {"started_ns": rollout_started, "completed_ns": rollout_completed,
               "elapsed_ms": (rollout_completed - rollout_started) / 1_000_000,
               **ready_summary(elapsed for _, elapsed in final.values()),
               "strategy": ROLLING_UPDATE, "min_ready_seconds": MIN_READY_SECONDS, "samples": samples,
               "min_ready_pods": min_ready, "max_active_pods": max_pods, "peak_vm_count": peak_vms,
               "initial_pod_uids": initial_uids, "replacement_pod_uids": final_uids, "evidence": final_rows,
               "service": {"cluster_ip": address, "before": before_service, "after": after_service, **traffic}}
    return {"tag": args.tag, "stage": args.stage, "topology": args.topology, "cache": args.cache,
            "replicas": args.replicas, "vm_count": len(vms), "image_pull_events": image_pull_events(work, args.cache),
            **ready_summary(elapsed for _, elapsed in initial.values()), "evidence": rows,
            "provenance": provenance(work, args, {**initial, **final}, vms), "baseline": baseline, **steady,
            "rollout": rollout}


def helper_exits(directory, generations, deadline):
    if not generations:
        raise RuntimeError("no microVM generations to verify")
    while True:
        files = {path.name: path for path in directory.iterdir() if not path.name.startswith(".")}
        if files.keys() - generations:
            raise RuntimeError(f"unexpected microVM exits: {sorted(files.keys() - generations)}")
        statuses = {name: int(path.read_text()) for name, path in files.items()}
        if any(statuses.values()):
            raise RuntimeError(f"unclean microVM helper wait status: {statuses}")
        if statuses.keys() == generations:
            return statuses
        if time.monotonic() >= deadline:
            raise RuntimeError(f"missing microVM exit status: {sorted(generations - statuses.keys())}")
        time.sleep(0.1)


def profile_receipts(directory, rows):
    files = {path.name: path for path in directory.glob("*.profraw")}
    expected = {f"{row['boot_id']}.profraw" for row in rows}
    if set(files) != expected:
        raise RuntimeError(f"expected precisely the guest boot profiles {sorted(expected)}, got {sorted(files)}")
    receipts = []
    for name, path in sorted(files.items()):
        if not path.is_file() or path.is_symlink() or not 0 < path.stat().st_size <= 64 * 1024 * 1024:
            raise RuntimeError(f"missing or invalid guest counters {path}")
        receipts.append({"name": name, "sha256": sha256(path), "bytes": path.stat().st_size})
    return receipts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("kubectl")
    parser.add_argument("unit")
    parser.add_argument("stage", choices=("stock", "train", "optimize", "optimize-microvm"))
    parser.add_argument("topology", choices=("microvm", "microvm-crun", "microvm-shared"))
    parser.add_argument("tag")
    parser.add_argument("cache", choices=("cold", "warm"))
    parser.add_argument("replicas", type=int)
    parser.add_argument("limit")
    parser.add_argument("--runtime-class-file", type=Path)
    parser.add_argument("--vmm-profile-name", help="instrumented VMM filename inside /run")
    args = parser.parse_args()
    if args.replicas < 1:
        parser.error("replicas must be positive")
    args.runtime = {"microvm": "dedicated", "microvm-crun": "crun", "microvm-shared": "shared"}[args.topology]
    if args.stage == "train" and (args.runtime != "dedicated" or args.cache != "warm"):
        parser.error("guest training requires dedicated microVMs with warm images")
    if args.runtime != "crun":
        check_kvm()
    if args.runtime == "shared" and not args.runtime_class_file:
        parser.error("shared measurement requires a microvm-shared RuntimeClass template")

    work = Workload(args.directory, args.kubectl, args.unit, args.topology)
    work.vmm_profiles = VmmProfiles(args.vmm_profile_name) if args.vmm_profile_name else None
    if work.vmm_profiles and (args.runtime == "crun" or args.stage != "stock"):
        parser.error("VMM training requires a stock server and a VM workload")
    if work.wait_for_nodes(1, training=args.stage == "train") != [NODE]:
        raise RuntimeError(f"expected a disposable {NODE} kubeconfig")
    exits = work.directory / "vmm-exits"
    if args.runtime != "crun" and any(exits.iterdir()):
        raise RuntimeError("microVM exit directory is not empty before measurement")
    profiles = work.directory / "guest-profiles"
    if args.stage == "train" and any(profiles.iterdir()):
        raise RuntimeError("guest counter directory is not empty before training")
    work.k("create", "namespace", NAMESPACE)
    try:
        if args.runtime != "crun":
            work.k("label", "node", NODE, f"{LABEL}=true", "--overwrite")
        if args.runtime == "dedicated":
            args.runtime_class = "microvm"
            work.apply({"apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
                        "metadata": {"name": args.runtime_class}, "handler": "microvm",
                        "scheduling": {"nodeSelector": {LABEL: "true"}}})
        elif args.runtime == "shared":
            template = args.runtime_class_file.read_bytes()
            args.shared_class_sha256 = hashlib.sha256(template).hexdigest()
            config = json.loads(work.k("create", "--dry-run=client", "-f", "-", "-o", "json", input=template.decode()))
            if config.get("kind") != "RuntimeClass" or config.get("handler") != "microvm-shared":
                raise RuntimeError("expected a microvm-shared RuntimeClass template")
            namespace = json.loads(work.k("get", "namespace", NAMESPACE, "-o", "json"))
            annotations = config["metadata"].setdefault("annotations", {})
            annotations["litek8s.dev/microvm-shared-namespace-uid"] = namespace["metadata"]["uid"]
            annotations["litek8s.dev/microvm-shared-idle-seconds"] = "0"
            config.setdefault("scheduling", {}).setdefault("nodeSelector", {})[LABEL] = "true"
            args.runtime_class = config["metadata"]["name"]
            work.apply(config)
        store = work.directory / "node/crun/images"
        if args.cache == "cold":
            check_cold_store(store)
        result = exercise_training(work, args) if args.stage == "train" else exercise_comparison(work, args)
        if args.cache == "cold":
            result["cold_pull_manifest"] = pulled_manifest(store, result["provenance"]["image_ids"])
    finally:
        try:
            if args.stage == "train":
                work.in_namespace("delete", "pods", "--all", "--timeout=150s", timeout=160)
            else:
                work.in_namespace("delete", f"deployment/{APP}", "--ignore-not-found", "--cascade=foreground",
                                  "--timeout=150s", timeout=160)
        finally:
            work.k("delete", "namespace", NAMESPACE, "--timeout=150s", timeout=160)

    if args.runtime != "crun":
        deadline = time.monotonic() + 45
        vms = {row["vm_id"] for row in result["evidence"] + result.get("rollout", {}).get("evidence", [])}
        while any((VMS / vm_id).exists() for vm_id in vms):
            if time.monotonic() >= deadline:
                raise RuntimeError("microVM resources did not shut down after Pod deletion")
            time.sleep(0.2)
        result["helper_wait_status"] = helper_exits(exits, vms, deadline)
        if work.vmm_profiles:
            result["vmm_profiles"] = work.vmm_profiles.collect(vms, work.directory / "vmm-profiles")
    if args.stage == "train":
        result["plugin_capabilities"] = work.plugin_capabilities
        result["guest_profiles"] = profile_receipts(profiles, result["evidence"])
    print(json.dumps(result, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
