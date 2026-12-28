#!/usr/bin/env python3
"""Compare the dedicated microVM Pod workflows on a provisioned upstream fixture."""

import argparse
import contextlib
import fcntl
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import stat
import subprocess
import sys
import time
import urllib.request
import uuid


KUBE_VERSION = "v1.37.3"
KATA_VERSION = "4.4.0"
# The published shim was built before the release tag's workflow-only update.
KATA_SHIM_REVISION = "3fa2b14eec026be731b345ca955eed4cdc74db26"
DRAGONBALL_REVISION = "f9cbda4d235b345340bf461e4aaba8c89e841d8d"
# Kata Deploy's Dragonball RuntimeClass budgets for both the guest and shim.
KATA_OVERHEAD = {"cpu": "250m", "memory": "130Mi"}
CONTAINERD_VERSION = "2.3.8"
HANDLER = "kata-dragonball"
SHIM = Path("/opt/kata/runtime-rs/bin/containerd-shim-kata-v2")
BOOT_ID = Path("/proc/sys/kernel/random/boot_id")
CASES = ("runtime-class", "independent-guests", "memory-subpath", "pod-service-and-dns", "network-policy", "guest-loopback-forward",
         "projection-refresh", "container-restart", "deployment-replacement", "guest-metrics",
         "local-pvc-replacement", "sandbox-teardown")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def until(check, seconds, message):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.5)
    raise RuntimeError(message)


def process_start(path):
    # The executable name in /proc/PID/stat can contain spaces and parentheses.
    return (path / "stat").read_text().rsplit(")", 1)[1].split()[19]


def sandbox_process(sandbox_id, shim, proc=Path("/proc")):
    require(re.fullmatch(r"[0-9a-f]{64}", sandbox_id), "unexpected CRI sandbox ID")
    candidates = []
    for process in proc.iterdir():
        if not process.name.isdecimal():
            continue
        try:
            command = (process / "cmdline").read_bytes().split(b"\0")
            pairs = set(zip(command, command[1:]))
            if (b"-id", sandbox_id.encode()) not in pairs or (b"-namespace", b"k8s.io") not in pairs:
                continue
            if not (process / "exe").samefile(shim):
                continue
            start = process_start(process)
            threads = [thread.name for thread in (process / "task").iterdir()
                       if (thread / "comm").read_text().strip() == "vmm_master"]
            vm_fds = []
            for fd in (process / "fd").iterdir():
                with contextlib.suppress(FileNotFoundError):
                    if os.readlink(fd) in {"anon_inode:kvm-vm", "anon_inode:[kvm-vm]"}:
                        vm_fds.append(fd.name)
            if len(threads) == 1 and vm_fds and process_start(process) == start:
                candidates.append({"pid": int(process.name), "start_ticks": start,
                                   "vmm_thread": int(threads[0]), "kvm_vm_fds": sorted(vm_fds)})
        except FileNotFoundError:
            continue
    require(len(candidates) == 1, f"expected one Kata Dragonball process with a live KVM VM for {sandbox_id}")
    return candidates[0]


class Fixture:
    def __init__(self, args):
        self.args = args
        self.output = args.output
        self.namespace = f"spec15-kata-{uuid.uuid4().hex[:10]}"
        self.runtime_class = self.namespace
        self.created_namespace = False
        self.created_classes = []
        self.kubectl = ["kubectl", "--kubeconfig", str(args.kubeconfig), "--context", args.context]
        self.crictl = ["crictl", "--runtime-endpoint", f"unix://{args.socket}"]
        self.records = {}
        self.features = {name: {"status": "blocked"} for name in CASES}
        self.report = {"lane": "upstream-kata-dragonball", "namespace": self.namespace,
                       "conformance": "not-run-in-this-lane", "skips": [],
                       "cases": self.features, "not_qualified": {
                           "shared-guest": "litek8s extension",
                           "host-namespaces-and-devices": "outside the comparison profile",
                           "additional-network-modes-and-device-integrations": "outside the comparison profile",
                           "other-controller-and-stream-variants": "need independent workload qualification",
                       }}

    def save(self, name, value):
        (self.output / name).write_text(json.dumps(value, indent=2) + "\n")

    def command(self, command, data=None, check=True, timeout=20):
        result = subprocess.run(command, input=json.dumps(data) if data is not None else None,
                                capture_output=True, text=True, timeout=timeout)
        with (self.output / "commands.log").open("a") as log:
            print(json.dumps(command), f"exit={result.returncode}", file=log)
            if result.stderr:
                print(result.stderr, file=log, end="")
        if check and result.returncode:
            raise RuntimeError(f"{command[0]} exited {result.returncode}: {result.stderr.strip()}")
        return result

    def k(self, *args, data=None, check=True, timeout=20):
        return self.command(self.kubectl + [f"--request-timeout={timeout}s", *args], data, check, timeout + 5)

    def p(self, *args, **kwargs):
        return self.k("--namespace", self.namespace, *args, **kwargs)

    def cr(self, *args):
        return json.loads(self.command(self.crictl + list(args)).stdout)

    def apply(self, obj):
        self.p("create", "-f", "-", data=obj)

    def get(self, kind, name):
        return json.loads(self.p("get", kind, name, "-o", "json").stdout)

    def exec(self, name, *command, container="app", check=True):
        return self.p("exec", name, "-c", container, "--", *command, check=check)

    def wait(self, kind, name):
        self.p("wait", "--for=condition=Ready", f"{kind}/{name}", "--timeout=180s", timeout=185)

    def preflight(self):
        import tomllib

        with os.fdopen(os.open("/dev/kvm", os.O_RDWR), "rb") as kvm:
            require(fcntl.ioctl(kvm.fileno(), 0xAE00, 0) == 12, "unexpected KVM API version")
            os.close(fcntl.ioctl(kvm.fileno(), 0xAE01, 0))
        require(stat.S_ISSOCK(self.args.socket.stat().st_mode), "CRI endpoint must be a local Unix socket")
        versions = json.loads(self.k("version", "-o", "json").stdout)
        require(all(versions[key]["gitVersion"] == KUBE_VERSION for key in ("clientVersion", "serverVersion")),
                f"both upstream kubectl and the server must be {KUBE_VERSION}")
        namespace = json.loads(self.k("get", "namespace", "kube-system", "-o", "json").stdout)
        require(namespace["metadata"]["uid"] == self.args.cluster_uid,
                "kube-system UID does not match the disposable fixture")
        node = json.loads(self.k("get", "node", self.args.node, "-o", "json").stdout)
        node_info = node["status"]["nodeInfo"]
        self.host_boot = BOOT_ID.read_text().strip()
        require(node_info["bootID"] == self.host_boot and node_info["kubeletVersion"] == KUBE_VERSION,
                "selected Node must be this local host running the pinned upstream kubelet")
        require(node_info["containerRuntimeVersion"] == f"containerd://{CONTAINERD_VERSION}",
                f"the upstream fixture uses containerd {CONTAINERD_VERSION}")
        require(not node.get("spec", {}).get("unschedulable") and any(
            condition["type"] == "Ready" and condition["status"] == "True" for condition in node["status"]["conditions"]),
            "selected fixture Node must be Ready and schedulable")
        self.selector = {"kubernetes.io/hostname": node["metadata"]["labels"]["kubernetes.io/hostname"]}
        self.node_name = node["metadata"]["name"]
        runtime = self.cr("info")["config"]["containerd"]
        handler = runtime["runtimes"].get(HANDLER, {})
        require(handler.get("runtimeType") == "io.containerd.kata.v2", f"CRI handler {HANDLER} must use the Kata shim")
        require(runtime["runtimes"][runtime["defaultRuntimeName"]]["runtimeType"] == "io.containerd.runc.v2",
                "the comparison needs the normal runc default handler")
        if handler.get("runtimePath"):
            require(Path(handler["runtimePath"]).samefile(SHIM), "configured runtime path is not the installed Rust shim")
        version = self.command([str(SHIM), "--version"]).stdout.strip()
        require(version.endswith(f"(Rust): id: io.containerd.kata.v2, version: {KATA_VERSION}, commit: {KATA_SHIM_REVISION}"),
                f"unexpected Kata shim version: {version}")
        config_path = Path((handler.get("options") or {}).get("ConfigPath", ""))
        require(config_path.is_absolute(), "the Kata RuntimeClass needs an absolute ConfigPath")
        with config_path.open("rb") as config_file:
            config = tomllib.load(config_file)
        require(config["runtime"]["hypervisor_name"] == "dragonball", "Kata handler is not configured for Dragonball")
        hypervisor = config["hypervisor"]["dragonball"]
        guest_kernel = Path(hypervisor["kernel"])
        guest_image = Path(hypervisor["image"])
        require(guest_kernel.is_absolute() and guest_image.is_absolute(), "Kata needs absolute guest kernel and image paths")
        self.save("versions.json", {"kubernetes": versions, "cluster_uid": self.args.cluster_uid,
                                    "node_name": self.node_name, "node_info": node_info, "host_kernel": platform.release(),
                                    "host_boot_id": self.host_boot, "kata": version, "kata_shim_revision": KATA_SHIM_REVISION,
                                    "dragonball_revision": DRAGONBALL_REVISION, "pod_overhead": KATA_OVERHEAD,
                                    "shim_sha256": digest(SHIM), "config_path": str(config_path),
                                    "config_sha256": digest(config_path), "guest_kernel_path": str(guest_kernel),
                                    "guest_kernel_sha256": digest(guest_kernel), "guest_image_path": str(guest_image),
                                    "guest_image_sha256": digest(guest_image), "workload_image": self.args.image})

    def runtime_class_case(self):
        self.k("create", "namespace", self.namespace)
        self.created_namespace = True
        self.k("create", "-f", "-", data={"apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
            "metadata": {"name": self.runtime_class}, "handler": HANDLER,
            "scheduling": {"nodeSelector": self.selector, "tolerations": [{"key": "spec15-kata", "operator": "Exists",
                                                                              "effect": "NoSchedule"}]},
            "overhead": {"podFixed": KATA_OVERHEAD}})
        self.created_classes.append(self.runtime_class)
        pod = self.pod("invalid", "invalid", kata=True)
        pod["spec"]["runtimeClassName"] += "-missing"
        denial = self.p("create", "-f", "-", data=pod, check=False)
        require(denial.returncode and "RuntimeClass" in denial.stderr and "not found" in denial.stderr,
                "missing RuntimeClass was not rejected at admission")
        pod = self.pod("invalid", "invalid", kata=True)
        pod["spec"]["nodeSelector"] = {"kubernetes.io/hostname": "conflicting-selector"}
        denial = self.p("create", "-f", "-", data=pod, check=False)
        require(denial.returncode and "conflict" in denial.stderr and "nodeSelector" in denial.stderr,
                "RuntimeClass selector conflict was not rejected")
        missing_handler = f"{self.runtime_class}-absent"
        self.k("create", "-f", "-", data={"apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass",
            "metadata": {"name": missing_handler}, "handler": missing_handler})
        self.created_classes.append(missing_handler)
        pod = self.pod("absent-handler", "absent-handler", kata=False)
        pod["spec"].update(runtimeClassName=missing_handler, nodeName=self.node_name)
        self.apply(pod)
        uid = self.get("pod", "absent-handler")["metadata"]["uid"]

        def sandbox_failure():
            events = json.loads(self.p("get", "events", "--field-selector", f"involvedObject.uid={uid}", "-o", "json").stdout)
            return next((e for e in events["items"] if e["reason"] == "FailedCreatePodSandBox" and missing_handler in e["message"]), None)

        event = until(sandbox_failure, 90, "node did not report the unavailable RuntimeClass handler")
        self.save("unavailable-handler-event.json", event)
        self.p("delete", "pod", "absent-handler", "--wait=true", "--timeout=30s", timeout=35)

    def container(self, name, command, **fields):
        return {"name": name, "image": self.args.image, "imagePullPolicy": "IfNotPresent", "command": command,
                "resources": {"requests": {"cpu": "20m", "memory": "8Mi"}, "limits": {"cpu": "250m", "memory": "32Mi"}},
                **fields}

    def pod(self, name, payload, kata):
        spec = {"automountServiceAccountToken": False, "terminationGracePeriodSeconds": 2}
        if not kata:
            spec["nodeSelector"] = self.selector
            spec["containers"] = [self.container("app", ["sh", "-ec", "mkdir -p /www; echo process >/www/index.html; exec httpd -f -p 8080 -h /www"],
                                                readinessProbe={"httpGet": {"path": "/", "port": 8080}, "periodSeconds": 1})]
        else:
            app_command = """echo app-started-$PAYLOAD
httpd -f -p 8080 -h /state/web &
server=$!
trap 'kill "$server" 2>/dev/null || true' EXIT
until [ -f /state/restart ]; do kill -0 "$server"; sleep 1; done
rm /state/restart
echo intentional-restart-$PAYLOAD
exit 23"""
            mounts = [{"name": "state", "mountPath": "/state"}, {"name": "ram", "mountPath": "/ram"}]
            spec.update(runtimeClassName=self.runtime_class, initContainers=[
                self.container("init", ["sh", "-ec", 'mkdir -p /state/web /ram/local; echo "$PAYLOAD" >/state/web/index.html; echo "loopback-$PAYLOAD" >/ram/local/index.html; echo "init-$PAYLOAD"'],
                               env=[{"name": "PAYLOAD", "value": payload}], volumeMounts=mounts),
                self.container("sidecar", ["httpd", "-f", "-p", "127.0.0.1:18081", "-h", "/ram/local"], restartPolicy="Always",
                               readinessProbe={"exec": {"command": ["wget", "-qO-", "http://127.0.0.1:18081/"]}, "periodSeconds": 1},
                               volumeMounts=[{"name": "ram", "mountPath": "/ram", "readOnly": True},
                                             {"name": "ram", "mountPath": "/ram-local", "subPath": "local", "readOnly": True}]),
            ], containers=[self.container("app", ["sh", "-ec", app_command], env=[{"name": "PAYLOAD", "value": payload}],
                                         readinessProbe={"httpGet": {"path": "/", "port": 8080}, "periodSeconds": 1},
                                         volumeMounts=[*mounts, {"name": "projection", "mountPath": "/projected", "readOnly": True}])],
                volumes=[{"name": "state", "emptyDir": {}}, {"name": "ram", "emptyDir": {"medium": "Memory", "sizeLimit": "4Mi"}},
                         {"name": "projection", "projected": {"sources": [
                             {"configMap": {"name": "projection"}}, {"secret": {"name": "projection"}},
                             {"downwardAPI": {"items": [{"path": "pod", "fieldRef": {"fieldPath": "metadata.name"}}]}},
                         ]}}])
        return {"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "labels": {"app": name}}, "spec": spec}

    def service(self, name):
        self.apply({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name},
                    "spec": {"selector": {"app": name}, "ports": [{"port": 8080, "targetPort": 8080}]}})

    def capture(self, name, checkpoint):
        pod = self.get("pod", name)
        metadata, spec, status = (pod[key] for key in ("metadata", "spec", "status"))
        require(spec["nodeName"] == self.node_name and spec["runtimeClassName"] == self.runtime_class,
                f"{name} has unexpected placement")
        require(spec["overhead"] == KATA_OVERHEAD and spec.get("nodeSelector") == self.selector
                and any(t["key"] == "spec15-kata" for t in spec["tolerations"]), "RuntimeClass admission defaults are missing")
        candidates = [item for item in self.cr("pods", "-o", "json").get("items", [])
                      if item["metadata"]["uid"] == metadata["uid"] and item["state"] == "SANDBOX_READY"]
        require(len(candidates) == 1, f"{name} must have exactly one ready sandbox with its Pod UID")
        sandbox_id = candidates[0]["id"]
        sandbox = self.cr("inspectp", "-o", "json", sandbox_id)
        cri_status = sandbox["status"]
        require(cri_status["id"] == sandbox_id and cri_status["metadata"]["uid"] == metadata["uid"]
                and cri_status["metadata"]["namespace"] == self.namespace and cri_status["metadata"]["name"] == name
                and cri_status["network"]["ip"] == status["podIP"], f"CRI identity does not match {name}")
        require(cri_status.get("runtimeHandler") == HANDLER, f"CRI did not report the selected Kata handler for {name}")
        process = sandbox_process(sandbox_id, SHIM)
        boot = self.exec(name, "cat", str(BOOT_ID)).stdout.strip()
        require(str(uuid.UUID(boot)) == boot and boot != self.host_boot, f"{name} did not report an independent guest boot ID")
        kernel = self.exec(name, "uname", "-r").stdout.strip()
        require(kernel, f"{name} did not report a guest kernel release")
        ipaddress.IPv4Address(status["podIP"])
        record = {"pod": name, "uid": metadata["uid"], "sandbox": sandbox_id, "boot": boot, "kernel": kernel,
                  "ip": status["podIP"], **process}
        self.save(f"{checkpoint}-{name}.json", {"identity": record, "pod": pod, "sandbox": sandbox})
        self.records[sandbox_id] = record
        return record

    def independent_guests(self):
        self.apply({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "projection"}, "data": {"config": "one"}})
        self.apply({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "projection"}, "stringData": {"fixture": "sample"}})
        self.apply(self.pod("process", "process", False))
        self.apply(self.pod("vm-a", "vm-a", True))
        template = self.pod("vm-b", "vm-b", True)
        self.apply({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "vm-b"}, "spec": {
            "replicas": 1, "selector": {"matchLabels": {"app": "vm-b"}}, "strategy": {"type": "Recreate"},
            "template": {"metadata": {"labels": template["metadata"]["labels"]}, "spec": template["spec"]},
        }})
        for service in ("process", "vm-a", "vm-b"):
            self.service(service)
        self.wait("pod", "process")
        self.wait("pod", "vm-a")
        require(self.exec("process", "cat", str(BOOT_ID)).stdout.strip() == self.host_boot,
                "the ordinary Pod did not run in the host kernel")
        self.save("process.json", self.get("pod", "process"))
        self.p("rollout", "status", "deployment/vm-b", "--timeout=180s", timeout=185)
        name = self.deployment_pod()
        self.first = self.capture("vm-a", "initial")
        self.second = self.capture(name, "initial")
        require(all(self.first[key] != self.second[key] for key in ("uid", "sandbox", "boot", "pid", "ip")),
                "the two Kata Pods did not have independent guests")
        for vm, payload in (("vm-a", "vm-a"), (name, "vm-b")):
            for container, expected in (("init", f"init-{payload}"), ("app", f"app-started-{payload}")):
                logs = self.p("logs", vm, "-c", container).stdout
                (self.output / f"{vm}-{container}.log").write_text(logs)
                require(expected in logs.splitlines(), f"{container} logs missing expected content")
            require(self.exec(vm, "stat", "-f", "-c", "%T", "/ram").stdout.strip() == "tmpfs", "memory emptyDir is not tmpfs")

    def memory_subpath(self):
        # Read the very same file through both views. The sidecar's health
        # check uses the full volume so a subPath failure stays isolated.
        for vm, payload in (("vm-a", "vm-a"), (self.deployment_pod(), "vm-b")):
            expected = f"loopback-{payload}"
            for path in ("/ram/local/index.html", "/ram-local/index.html"):
                result = self.exec(vm, "cat", path, container="sidecar", check=False)
                require(result.returncode == 0 and result.stdout.strip() == expected,
                        f"{vm} sidecar cannot see init data at {path}: {result.stderr.strip()}")
            write = self.exec(vm, "touch", "/ram-local/invalid", container="sidecar", check=False)
            require(write.returncode and "Read-only file system" in write.stderr, "sidecar subPath must be read-only")

    def deployment_pod(self):
        pods = json.loads(self.p("get", "pod", "-l", "app=vm-b", "-o", "json").stdout)["items"]
        active = [pod["metadata"]["name"] for pod in pods if "deletionTimestamp" not in pod["metadata"]
                  and any(c["type"] == "Ready" and c["status"] == "True" for c in pod["status"].get("conditions", []))]
        require(len(active) == 1, "expected exactly one Ready Deployment Pod")
        return active[0]

    def network(self):
        process_ip = self.get("pod", "process")["status"]["podIP"]
        evidence = []
        for source, destination, payload in (("process", self.first["ip"], "vm-a"), ("vm-a", process_ip, "process"),
                ("vm-a", self.second["ip"], "vm-b"), (self.second["pod"], self.first["ip"], "vm-a"),
                ("process", f"vm-a.{self.namespace}.svc.{self.args.cluster_domain}", "vm-a")):
            response = self.exec(source, "wget", "-T", "5", "-qO-", f"http://{destination}:8080/").stdout.strip()
            evidence.append({"from": source, "to": destination, "response": response})
            self.save("traffic.json", evidence)
            require(response == payload, f"{source} did not receive expected content from {destination}")

    def network_policy(self):
        self.apply({"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": {"name": "fixture-ingress"},
                    "spec": {"podSelector": {"matchLabels": {"app": "vm-a"}}, "policyTypes": ["Ingress"],
                             "ingress": [{"from": [{"podSelector": {"matchLabels": {"app": "process"}}}],
                                          "ports": [{"protocol": "TCP", "port": 8080}]}]}})
        url = f"http://{self.first['ip']}:8080/"

        def denied():
            response = self.exec(self.second["pod"], "wget", "-T", "3", "-O-", url, check=False)
            return response.stderr if response.returncode and re.search(r"wget:.*(?:timed out|refused)", response.stderr, re.I) else None

        (self.output / "network-policy-denial.log").write_text(until(denied, 40, "policy did not block Kata-to-Kata ingress"))
        require(self.exec("process", "wget", "-T", "5", "-qO-", url).stdout.strip() == "vm-a",
                "policy blocked the allowed ordinary-to-Kata client")
        self.p("delete", "networkpolicy", "fixture-ingress")
        until(lambda: self.exec(self.second["pod"], "wget", "-T", "3", "-qO-", url, check=False).stdout.strip() == "vm-a",
              40, "deleting the test policy did not restore Kata traffic")
        require(self.capture("vm-a", "after-policy") == self.first and self.capture(self.second["pod"], "after-policy") == self.second,
                "network policy changed a guest identity")

    def forwarding(self):
        direct = self.exec(self.second["pod"], "wget", "-T", "3", "-qO-", f"http://{self.first['ip']}:18081/", check=False)
        require(direct.returncode, "the loopback-only sidecar answered on the Pod IP")
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            local_port = port.getsockname()[1]
        with (self.output / "port-forward.log").open("w") as log:
            forward = subprocess.Popen(self.kubectl + ["-n", self.namespace, "port-forward", "--address", "127.0.0.1",
                                       "pod/vm-a", f"{local_port}:18081"], stdout=log, stderr=subprocess.STDOUT)
            try:
                def reply():
                    require(forward.poll() is None, "kubectl port-forward exited")
                    try:
                        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                        with opener.open(f"http://127.0.0.1:{local_port}/", timeout=2) as response:
                            return response.read().decode().strip()
                    except OSError:
                        return None
                body = until(reply, 25, "guest loopback forwarding timed out")
                require(body == "loopback-vm-a", "forwarded connection did not reach the native sidecar")
            finally:
                if forward.poll() is None:
                    forward.terminate()
                try:
                    forward.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    forward.kill()
                    forward.wait()

    def projection(self):
        result = self.exec("vm-a", "cat", "/projected/config", "/projected/fixture", "/projected/pod").stdout
        require(result == "onesamplevm-a", "projected ConfigMap, Secret, or Downward API data is wrong")
        self.p("patch", "configmap", "projection", "--type=merge", "-p", '{"data":{"config":"two"}}')
        until(lambda: self.exec("vm-a", "cat", "/projected/config").stdout == "two", 180, "ConfigMap projection did not refresh")
        current = self.capture("vm-a", "projection")
        require(current == self.first, "projection refresh replaced the Kata sandbox")

    def restart(self):
        self.exec("vm-a", "touch", "/state/restart")
        def restarted():
            pod = self.get("pod", "vm-a")
            return any(status["name"] == "app" and status["restartCount"] == 1 and status["ready"]
                       for status in pod["status"].get("containerStatuses", []))
        until(restarted, 120, "application container did not come back Ready after restart")
        logs = self.p("logs", "vm-a", "-c", "app", "--previous").stdout
        (self.output / "vm-a-app-previous.log").write_text(logs)
        require("intentional-restart-vm-a" in logs.splitlines(), "kubectl logs --previous did not return the prior attempt")
        require(self.capture("vm-a", "restart") == self.first, "container restart changed Kata sandbox, process, or boot ID")

    def replacement(self):
        self.p("set", "env", "deployment/vm-b", "--containers=app", "PAYLOAD=vm-b-next")
        self.p("rollout", "status", "deployment/vm-b", "--timeout=180s", timeout=185)
        name = self.deployment_pod()
        replacement = self.capture(name, "replacement")
        require(all(replacement[key] != self.second[key] for key in ("uid", "sandbox", "boot")),
                "Deployment replacement reused the old Pod or Kata guest")
        require("app-started-vm-b-next" in self.p("logs", name, "-c", "app").stdout.splitlines(),
                "the replacement did not start the updated workload")
        require(self.capture("vm-a", "after-replacement") == self.first, "Deployment replacement disturbed the independent guest")

    def metrics(self):
        def sample():
            response = self.k("get", "--raw", f"/apis/metrics.k8s.io/v1beta1/namespaces/{self.namespace}/pods/vm-a", check=False)
            if response.returncode:
                return None
            metrics = json.loads(response.stdout)
            metrics_names = {container["name"] for container in metrics["containers"]
                             if all(container.get("usage", {}).get(key) for key in ("cpu", "memory"))}
            return metrics if {"app", "sidecar"} <= metrics_names else None

        self.save("vm-a-metrics.json", until(sample, 150, "metrics did not report CPU and memory for both Kata containers"))
        require(self.capture("vm-a", "metrics") == self.first, "metrics case changed the guest identity")

    def local_pvc(self):
        # Release the first workload's VMs before booting storage replacements.
        self.p("delete", "deployment", "vm-b", "--cascade=foreground", "--wait=true", "--timeout=90s", timeout=95)
        self.p("delete", "pod", "vm-a", "--wait=true", "--timeout=90s", timeout=95)
        pvc_name = "fixture-data"
        pod_name = "local-data"
        self.apply({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": pvc_name},
                    "spec": {"storageClassName": self.args.storage_class, "accessModes": ["ReadWriteOnce"],
                             "resources": {"requests": {"storage": "16Mi"}}}})
        pod = self.pod(pod_name, pod_name, True)
        pod["spec"]["volumes"].append({"name": "local-data", "persistentVolumeClaim": {"claimName": pvc_name}})
        pod["spec"]["containers"][0]["volumeMounts"].append({"name": "local-data", "mountPath": "/data"})
        self.apply(pod)
        self.wait("pod", pod_name)
        first = self.capture(pod_name, "before-local-pvc-replacement")
        claim = self.get("pvc", pvc_name)
        volume_name = claim["spec"]["volumeName"]
        volume = json.loads(self.k("get", "pv", volume_name, "-o", "json").stdout)
        require(claim["status"]["phase"] == "Bound" and volume["spec"]["claimRef"]["uid"] == claim["metadata"]["uid"]
                and ("local" in volume["spec"] or "hostPath" in volume["spec"])
                and volume["spec"].get("nodeAffinity", {}).get("required"), "fixture did not provision a node-local filesystem volume")
        self.save("local-pvc.json", {"claim": claim, "volume": volume})
        payload = f"spec15-local-{self.namespace}"
        self.exec(pod_name, "sh", "-ec", 'printf "%s" "$1" > /data/sentinel', "sh", payload)
        self.p("delete", "pod", pod_name, "--wait=true", "--timeout=90s", timeout=95)
        self.apply(pod)
        self.wait("pod", pod_name)
        second = self.capture(pod_name, "after-local-pvc-replacement")
        require(all(second[key] != first[key] for key in ("uid", "sandbox", "boot")), "local PVC replacement reused the old guest")
        require(self.get("pvc", pvc_name)["spec"]["volumeName"] == volume_name
                and self.exec(pod_name, "cat", "/data/sentinel").stdout == payload, "local PVC data did not survive Pod replacement")

    def cleanup(self):
        if self.created_namespace:
            self.k("delete", "namespace", self.namespace, "--wait=true", "--timeout=120s", timeout=125)
            self.created_namespace = False
        while self.created_classes:
            self.k("delete", "runtimeclass", self.created_classes[-1], "--wait=true", "--timeout=30s", timeout=35)
            self.created_classes.pop()

    def teardown(self):
        self.cleanup()
        def guests_gone():
            if any(item["id"] in self.records for item in self.cr("pods", "-o", "json").get("items", [])):
                return False
            for record in self.records.values():
                with contextlib.suppress(FileNotFoundError):
                    if process_start(Path(f"/proc/{record['pid']}")) == record["start_ticks"]:
                        return False
            return True
        until(guests_gone, 90, "owned Kata sandbox or shim remained after namespace deletion")

    def run(self):
        cases = (self.runtime_class_case, self.independent_guests, self.memory_subpath, self.network, self.network_policy, self.forwarding,
                 self.projection, self.restart, self.replacement, self.metrics, self.local_pvc, self.teardown)
        omitted = {}
        if not self.args.network_policy:
            omitted["network-policy"] = "ingress enforcement check requires --network-policy"
        if not self.args.metrics:
            omitted["guest-metrics"] = "metrics server check requires --metrics"
        if not self.args.storage_class:
            omitted["local-pvc-replacement"] = "local PVC check requires --storage-class"
        try:
            self.preflight()
            for name, case in zip(CASES, cases, strict=True):
                if name in omitted:
                    self.features[name] = {"status": "skipped", "reason": omitted[name]}
                    self.report["skips"].append({"name": name, "reason": omitted[name]})
                    continue
                print(f"Spec 15 Kata: {name}", flush=True)
                try:
                    case()
                except Exception as error:
                    self.features[name] = {"status": "failed", "error": str(error)}
                    if name in {"memory-subpath", "guest-loopback-forward"}:
                        continue
                    raise
                self.features[name] = {"status": "passed"}
            failures = [name for name, row in self.features.items() if row["status"] == "failed"]
            require(not failures, f"failed reference checks: {failures}")
        except (Exception, KeyboardInterrupt) as error:
            self.report["failure"] = str(error) or type(error).__name__
            if self.created_namespace:
                for kind in ("pods", "events", "services"):
                    try:
                        result = self.p("get", kind, "-o", "json", check=False)
                        (self.output / f"failure-{kind}.json").write_text(result.stdout)
                    except (OSError, subprocess.SubprocessError):
                        pass
            try:
                self.cleanup()
            except Exception as cleanup_error:
                self.report["cleanup_failure"] = str(cleanup_error)
            raise
        finally:
            self.save("results.json", self.report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", type=Path, required=True)
    parser.add_argument("--context", required=True)
    parser.add_argument("--cluster-uid", required=True, help="recorded kube-system UID of the disposable fixture")
    parser.add_argument("--node", required=True, help="local KVM Node name")
    parser.add_argument("--socket", type=Path, default=Path("/run/containerd/containerd.sock"))
    parser.add_argument("--image", default="docker.io/library/busybox:1.36.1")
    parser.add_argument("--cluster-domain", default="cluster.local")
    parser.add_argument("--network-policy", action="store_true", help="require CNI ingress policy enforcement")
    parser.add_argument("--storage-class", help="run the PVC replacement case with this local filesystem StorageClass")
    parser.add_argument("--metrics", action="store_true", help="require CPU and memory metrics for both guest containers")
    parser.add_argument("output", type=Path, help="new results directory")
    args = parser.parse_args()
    try:
        require(sys.platform == "linux" and platform.machine() == "x86_64" and os.geteuid() == 0,
                "use root on the disposable Linux amd64 Kata fixture Node")
        require(sys.version_info >= (3, 11), "Python 3.11 or newer is required")
        require(all(shutil.which(tool) for tool in ("kubectl", "crictl")), "kubectl and crictl are required")
        require(args.kubeconfig.is_file() and args.socket.is_absolute(), "supply an explicit kubeconfig and absolute local CRI socket")
        require(re.fullmatch(r"[a-zA-Z0-9_./:@+-]+", args.image), "invalid image reference")
        require(re.fullmatch(r"[a-z0-9.-]+", args.cluster_domain), "invalid cluster domain")
        os.umask(0o077)
        args.output.mkdir(mode=0o700)
        Fixture(args).run()
        return 0
    except (Exception, KeyboardInterrupt) as error:
        print(f"Spec 15 Kata comparison failed: {error or type(error).__name__}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
