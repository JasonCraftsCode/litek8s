#!/usr/bin/env python3
"""Qualify the pinned Hetzner CCM on the disposable Spec 12 bundled VMs."""

import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

from local_provider import INGRESS, INSTANCE, NODES, ORIGIN, SERVERS, TOKEN, UID_LABEL

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[3] / "bench"
SYSTEM = ("-n", "kube-system")
WORKLOAD = ("-n", "spec12-hetzner-ccm")
CCM = "deployment/hcloud-cloud-controller-manager"
CCM_SELECTOR = "app=hcloud-cloud-controller-manager"
UNIT = "spec12-hcloud-provider"
UNINITIALIZED = "node.cloudprovider.kubernetes.io/uninitialized"
FINALIZER = "service.kubernetes.io/load-balancer-cleanup"
LABELS = {
    "node.kubernetes.io/instance-type": INSTANCE,
    "topology.kubernetes.io/region": "fsn1",
    "topology.kubernetes.io/zone": "fsn1-dc14",
    "instance.hetzner.cloud/provided-by": "cloud",
}
BOOTSTRAP_TAINT = {"key": UNINITIALIZED, "value": "true", "effect": "NoSchedule"}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(args, *, env=None, timeout=30):
    result = subprocess.run(args, env=env, timeout=timeout, text=True, capture_output=True)
    if result.returncode:
        # Commands may contain paths to private kubeconfig and the synthetic token.
        raise RuntimeError(f"{Path(args[0]).name} exited {result.returncode}: {result.stderr.strip()}")
    return result.stdout.strip()


def wait_for(label, timeout, observe, accept=bool):
    deadline = time.monotonic() + timeout
    while True:
        observed = observe()
        if accept(observed):
            print(f"PASS {label}", flush=True)
            return observed
        if time.monotonic() >= deadline:
            raise RuntimeError(f"timed out waiting for {label}. Last observation: {observed!r}")
        time.sleep(2)


def condition(obj, kind, value, message=""):
    return any(entry["type"] == kind and entry["status"] == value
               and message in entry.get("message", "")
               for entry in obj.get("status", {}).get("conditions", []))


def cloud_fields(node):
    labels = node["metadata"].get("labels", {})
    spec = node["spec"]
    return {
        "providerID": spec.get("providerID"),
        "uid": node["metadata"]["uid"],
        "podCIDR": spec.get("podCIDR"),
        "podCIDRs": spec.get("podCIDRs", []),
        "labels": {key: labels.get(key) for key in LABELS},
        "addresses": sorted((entry["type"], entry["address"])
                            for entry in node.get("status", {}).get("addresses", [])),
        "taints": spec.get("taints", []),
    }


def initialized(fields, name):
    server_id, ip = NODES[name]
    return (fields["providerID"] == f"hcloud://{server_id}" and fields["labels"] == LABELS
            and fields["addresses"] == [("ExternalIP", ip), ("Hostname", name)]
            and not any(taint["key"] == UNINITIALIZED for taint in fields["taints"]))


def local_config(config):
    cluster, = config["clusters"]
    settings = cluster["cluster"]
    url = urlsplit(settings["server"])
    require(url.scheme == "https" and url.hostname == "127.0.0.1" and url.port is not None
            and not (url.username or url.path or url.query or url.fragment or settings.get("proxy-url")),
            "expected the bundled fixture's HTTPS loopback tunnel without a proxy")
    user, = config["users"]
    require(not (user["user"].get("exec") or user["user"].get("auth-provider")),
            "expected the bundled fixture's kubeconfig without a credential plugin")


def qualify(work, expected_uid, output, timeout, env):
    def k(*args):
        return run(["kubectl", "--kubeconfig", env["KUBECONFIG"], "--request-timeout=10s", *args], env=env)

    def get(*args):
        result = k("get", *args, "--ignore-not-found", "-o", "json")
        return json.loads(result) if result else None

    def vm(*args):
        return run([str(BENCH / "vm.sh"), *args], env=env)

    def guest(*args):
        return vm("ssh", "lk1", shlex.join(args))

    def provider(path, data=None):
        args = ["curl", "--noproxy", "*", "-fsS", "--max-time", "5",
                "-H", f"Authorization: Bearer {TOKEN}", ORIGIN + path]
        if data is not None:
            args += ["-H", "Content-Type: application/json", "--data", json.dumps(data)]
        return json.loads(guest(*args))

    def record(name, value):
        output.joinpath(name + ".json").write_text(json.dumps(value, indent=2) + "\n")

    def nodes():
        return {node["metadata"]["name"]: node for node in get("nodes")["items"]}

    def echo_pods():
        return get(*WORKLOAD, "pods", "-l", "app=echo")["items"]

    def service():
        return get(*WORKLOAD, "service/echo")

    def lease(name):
        return get("-n", "kube-node-lease", f"lease/{name}")["spec"]["renewTime"]

    def save_diagnostics():
        for name, observe in (
            ("provider.log", lambda: guest("sudo", "-n", "journalctl", "--no-pager", "-u", UNIT)),
            ("ccm-last.log", lambda: k(*SYSTEM, "logs", CCM, "--tail=300")),
            ("events.log", lambda: k("get", "events", "-A", "-o", "wide")),
            ("nodes.json", lambda: k("get", "nodes", "-o", "json")),
            ("echo-service.json", lambda: k(*WORKLOAD, "get", "service/echo", "-o", "json")),
        ):
            try:
                output.joinpath(name).write_text(observe() + "\n")
            except (RuntimeError, subprocess.TimeoutExpired) as error:
                output.joinpath(name).write_text(str(error) + "\n")

    require(get("namespace/kube-system")["metadata"]["uid"] == expected_uid,
            f"API UID differs from the bundled cluster provisioned in {work}")
    version = json.loads(k("get", "--raw=/version"))
    require(version["gitVersion"].endswith("+litek8s"), "expected litek8s")
    record("version", version)
    integrations = json.loads(k("get", "--raw=/litek8s/v1/integrations"))
    record("integrations", integrations)
    require(all(integrations.get(key) == value for key, value in {
        "cloudProvider": "external", "loadBalancerOwner": "external", "podRoutesOwner": "bundled",
    }.items()), f"unexpected ownership settings: {integrations}")
    for args in (("namespace/spec12-hetzner-ccm",), (*SYSTEM, CCM), (*SYSTEM, "secret/hcloud")):
        require(get(*args) is None, f"existing fixture resource: {args[-1]}")

    before = nodes()
    require(set(before) == set(NODES), f"expected disposable nodes {list(NODES)}")
    for name, node in before.items():
        require(BOOTSTRAP_TAINT in node["spec"].get("taints", []) and not node["spec"].get("providerID")
                and node["spec"].get("podCIDR") and condition(node, "Ready", "True")
                and ("InternalIP", NODES[name][1]) in cloud_fields(node)["addresses"],
                f"{name} is missing its fresh external-cloud bootstrap state")
    record("nodes-before", {name: cloud_fields(node) for name, node in before.items()})

    manifest = output / "ccm.yaml"
    manifest.write_text(run(["bash", str(HERE / "render.sh"), "--local"], env=env, timeout=90) + "\n")
    remote_provider = "/tmp/spec12-hcloud-provider.py"
    try:
        vm("scp", "lk1", str(HERE / "local_provider.py"), remote_provider)
        guest("sudo", "-n", "systemd-run", "--unit", UNIT, "--property=Type=exec",
              "--uid=bench", "python3", "-u", remote_provider)
        guest("curl", "--noproxy", "*", "-fsS", "--retry", "5", "--retry-connrefused",
              "--max-time", "5", "-H", f"Authorization: Bearer {TOKEN}", ORIGIN + "/fixture/state")
        require(not provider("/fixture/state")["balancers"], "expected an empty provider")

        k("create", "-f", str(HERE / "workload.yaml"))
        wait_for("bootstrap taint prevents echo scheduling", timeout, echo_pods, lambda pods:
                 len(pods) == 2 and all(not pod["spec"].get("nodeName") and
                                         condition(pod, "PodScheduled", "False", UNINITIALIZED)
                                         for pod in pods))
        require(not service().get("status", {}).get("loadBalancer", {}).get("ingress"),
                "expected external LoadBalancer ingress to be unset before CCM starts")

        k(*SYSTEM, "create", "secret", "generic", "hcloud", f"--from-literal=token={TOKEN}")
        k("create", "-f", str(manifest))
        cloud = wait_for("CCM initializes all three Nodes", timeout,
                         lambda: {name: cloud_fields(node) for name, node in nodes().items()},
                         lambda fields: set(fields) == set(NODES) and
                         all(initialized(fields[name], name) for name in NODES))
        for name, fields in cloud.items():
            original = cloud_fields(before[name])
            require(all(fields[key] == original[key] for key in ("uid", "podCIDR", "podCIDRs")),
                    f"CCM changed {name}'s identity or Pod CIDR")
        record("nodes-initialized", cloud)
        pods = wait_for("echo replicas ready", timeout, echo_pods, lambda items:
                        len(items) == 2 and all(condition(pod, "Ready", "True") for pod in items))
        pod_names = {pod["metadata"]["name"] for pod in pods}
        live = wait_for("CCM publishes LoadBalancer ingress and finalizer", timeout, service,
                        lambda svc: FINALIZER in svc["metadata"].get("finalizers", []) and
                        svc.get("status", {}).get("loadBalancer", {}).get("ingress") ==
                        [{"ip": INGRESS, "ipMode": "VIP"}])
        record("service-active", live)
        uid = live["metadata"]["uid"]
        node_port = live["spec"]["ports"][0]["nodePort"]
        require(30000 <= node_port <= 32767, f"unexpected NodePort {node_port}")

        def balancer(state):
            return next((lb for lb in state["balancers"] if lb["labels"].get(UID_LABEL) == uid), None)

        def configured(lb):
            return (lb and {target["server"]["id"] for target in lb["targets"]} == set(SERVERS)
                    and all(not target.get("use_private_ip") for target in lb["targets"])
                    and any(port["listen_port"] == 80 and port["destination_port"] == node_port
                            for port in lb["services"]))

        lb = wait_for("provider has Service UID, server targets and NodePort destination", timeout,
                      lambda: balancer(provider("/fixture/state")), configured)
        record("provider-active", lb)

        def probe_targets():
            echo = {}
            for target in lb["targets"]:
                server = SERVERS[target["server"]["id"]]
                ip = server["public_net"]["ipv4"]["ip"]
                try:
                    echo[server["name"]] = guest("curl", "--noproxy", "*", "-fsS", "--max-time", "5",
                                                  f"http://{ip}:{node_port}/hostname")
                except RuntimeError as error:
                    echo[server["name"]] = str(error)
            return echo

        def verify_traffic(label):
            return wait_for(label, timeout, probe_targets,
                            lambda replies: all(name in pod_names for name in replies.values()))

        record("nodeport-active", verify_traffic("echo responds through every configured NodePort target"))
        output.joinpath("ccm-before-restart.log").write_text(k(*SYSTEM, "logs", CCM) + "\n")

        k(*SYSTEM, "scale", CCM, "--replicas=0")
        wait_for("CCM Pod exits", timeout, lambda: get(*SYSTEM, "pods", "-l", CCM_SELECTOR)["items"],
                 lambda items: not items)
        run([str(BENCH / "spec12-cluster.sh"), "agent", "lk2"], env=env, timeout=90)
        before_lease = lease("lk2")
        observed = wait_for("worker rejoins and renews Lease with CCM stopped", timeout,
                            lambda: (lease("lk2"), get("node/lk2")),
                            lambda item: item[0] > before_lease and condition(item[1], "Ready", "True"))
        require(cloud_fields(observed[1]) == cloud["lk2"], "worker cloud fields changed after restart")
        record("worker-after-restart", {"renewTime": observed[0], "node": cloud_fields(observed[1])})
        during = service()
        require(all(during[key] == live[key] for key in ("status", "spec")) and
                during["metadata"]["uid"] == uid and FINALIZER in during["metadata"].get("finalizers", []),
                "Service changed while CCM was stopped")
        record("nodeport-ccm-stopped", verify_traffic("NodePort traffic survives CCM stop and worker restart"))

        provider("/fixture/delete-outage", {"enabled": True})
        k(*WORKLOAD, "delete", "service/echo", "--wait=false")
        held = service()
        require(held and held["metadata"].get("deletionTimestamp") and
                FINALIZER in held["metadata"].get("finalizers", []),
                "Service should retain its CCM finalizer during deletion")
        record("service-ccm-stopped", held)
        k(*SYSTEM, "scale", CCM, "--replicas=1")
        blocked = wait_for("restarted CCM attempts provider deletion and receives 503", timeout,
                           lambda: provider("/fixture/state"),
                           lambda state: state["attempts"].get("delete_unavailable", 0) > 0)
        held = service()
        require(balancer(blocked) and held and held["metadata"].get("deletionTimestamp") and
                FINALIZER in held["metadata"].get("finalizers", []),
                "Service and provider Load Balancer must remain after the failed delete")
        record("provider-delete-outage", blocked)
        record("service-delete-outage", held)

        provider("/fixture/delete-outage", {"enabled": False})
        wait_for("CCM clears finalizer after provider recovery", timeout, service, lambda svc: svc is None)
        recovered = provider("/fixture/state")
        require(not balancer(recovered) and recovered["attempts"].get("deleted") == 1,
                "CCM did not delete the Load Balancer for the Service UID")
        record("provider-recovered", recovered)
        print("PASS provider Load Balancer removed", flush=True)

        k("delete", "namespace/spec12-hetzner-ccm", "--wait=false")
        wait_for("fixture namespace removed", timeout, lambda: get("namespace/spec12-hetzner-ccm"),
                 lambda namespace: namespace is None)
        save_diagnostics()
        k("delete", "-f", str(manifest), "--wait=false")
        k(*SYSTEM, "delete", "secret/hcloud", "--wait=false")
        guest("sudo", "-n", "systemctl", "stop", UNIT)
        guest("rm", "-f", remote_provider)
    except Exception:
        save_diagnostics()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new directory for results")
    parser.add_argument("--timeout", type=int, default=240, help="seconds allowed per check")
    args = parser.parse_args()
    require(args.timeout > 0, "--timeout must be positive")
    work = Path(os.environ.get("BENCH_WORK", ""))
    require(work.is_absolute(), "set BENCH_WORK to the bundled fixture's absolute scratch path")
    require((work / "spec12-profile").read_text().strip() == "bundled", "expected the bundled VM profile")
    for name in NODES:
        require(not os.environ.get(f"BENCH_HOST_{name}") and not (work / "vms" / name / "target").exists(),
                f"{name} must be a locally booted disposable guest")
    uid = (work / "spec12-cluster.uid").read_text().strip()
    require(uid, "missing bundled cluster UID")
    config = json.loads(run(["kubectl", "--kubeconfig", str(work / "spec12.kubeconfig"),
                             "config", "view", "--minify", "--flatten", "--raw", "-o", "json"]))
    local_config(config)
    args.output.mkdir(mode=0o700, parents=True)
    with tempfile.NamedTemporaryFile(mode="w", prefix="spec12-kubeconfig-") as pinned:
        json.dump(config, pinned)
        pinned.flush()
        env = {**os.environ, "KUBECONFIG": pinned.name, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
        qualify(work, uid, args.output, args.timeout, env)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        sys.exit(f"FAIL {error}")
