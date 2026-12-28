"""Drive the independent fleet CLI against two disposable cluster APIs and a synthetic Node."""

from contextlib import ExitStack
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from drill import environment, serve
from recovery import api, management


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def config(root, servers):
    """Select only the generated loopback contexts. Never load the user's kubeconfig."""
    merged = {"apiVersion": "v1", "kind": "Config", "clusters": [], "users": [], "contexts": []}
    for name, (url, directory, _) in servers.items():
        raw = subprocess.check_output(["kubectl", "--kubeconfig", directory / "admin", "config", "view",
                                       "--raw", "-o", "json"], env=environment(root), timeout=10)
        view = json.loads(raw)
        check(view["current-context"] == "litek8s" and url.startswith("https://127.0.0.1:")
              and view["clusters"][0]["cluster"]["server"] == url, "unexpected client target")
        for key in ("clusters", "users"):
            merged[key].append(dict(view[key][0], name=name))
        merged["contexts"].append({"name": name, "context": {"cluster": name, "user": name}})
    path = root / "sites.json"
    path.write_text(json.dumps(merged))
    path.chmod(0o600)
    return path


def run(binary, root):
    planner = Path(__file__).resolve().parents[2] / "examples/fleet/planner.py"
    with ExitStack() as stack:
        leader = stack.enter_context(serve(binary, root / "first", init=True))
        source = stack.enter_context(serve(binary, root / "second", leader=leader))
        stack.enter_context(serve(binary, root / "third", leader=leader))
        destination = stack.enter_context(serve(binary, root / "other"))
        voters = management(source, "servers")["servers"]
        check(len(voters) == 3 and all(v["voter"] for v in voters)
              and any(v["name"] == "first" and v["leader"] for v in voters), "expected a three-voter source")
        sites = config(root, {"source": source, "destination": destination})
        a, b = [api(s, "/api/v1/namespaces/kube-system")["metadata"]["uid"] for s in (source, destination)]
        check(a and b and a != b, "cluster identities must differ")
        node = {"apiVersion": "v1", "kind": "Node", "metadata": {"name": "worker", "annotations": {
            "cluster.litek8s.dev/role": "agent", "fleet.litek8s.dev/machine-id": "host-1"}}}
        created = api(leader, "/api/v1/nodes", node)
        uid = created["metadata"]["uid"]
        ready = {"metadata": {"uid": uid}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}}
        subprocess.run(["kubectl", "--kubeconfig", sites, "--context", "source", "patch", "node", "worker",
                        "--subresource=status", "--type=merge", "-p", json.dumps(ready)],
                       stdout=subprocess.DEVNULL, env=environment(root), check=True, timeout=20)
        record = dict(machineId="host-1", nodeName="worker", revision=1, online=True,
                      confirmedAt=time.time(), membership=dict(clusterId=a, nodeUid=uid))
        inventory = root / "host.json"
        inventory.write_text(json.dumps(record))

        def plan(expected, *args):
            result = subprocess.run([sys.executable, planner, inventory, "move-1", "1", b,
                                     "--kubeconfig", sites, "--cluster", a + "=source",
                                     "--cluster", b + "=destination", *args],
                                    env=environment(root), text=True, stdout=subprocess.PIPE, timeout=45)
            check(result.returncode == (0 if expected[-1] == "Accept" else 2), "unexpected plan exit")
            report = json.loads(result.stdout)
            actual = [item["decision"] for item in report["assessments"]]
            check(actual == expected, f"expected {expected}, got {actual}")
            print(" -> ".join(actual), report["next"], flush=True)
            return report

        warning = plan(["Accept", "Warn"])["assessments"][-1]["warningId"]
        accepted = plan(["Accept", "Accept"], "--acknowledge", warning)
        check(accepted["next"] == "RequestDrain", "expected drain preview")
        api(destination, "/api/v1/nodes", node)
        plan(["Refuse"], "--acknowledge", warning)
        after = api(leader, "/api/v1/nodes/worker")
        check(after["metadata"]["uid"] == uid and not after.get("spec", {}).get("unschedulable"),
              "preview changed source membership or scheduling")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        run(Path(sys.argv[1]).resolve(strict=True), Path(folder))
