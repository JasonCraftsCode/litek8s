#!/usr/bin/env python3
"""Move a worker across two disposable local PGO fixture clusters and back.

Only run on a fresh pgo-run.sh fixture with no attached hosts. Use four
guests for --replacement and three for an empty worker.
Use a new fixture after a failure. Never point this at existing Nodes.
"""

import argparse
import hashlib
import json
import os
import runpy
import shlex
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from node.probe import busybox_image

HERE = Path(__file__).resolve().parent
VM = HERE / "vm.sh"
PLANNER = runpy.run_path(str(HERE.parent / "examples/fleet/planner.py"))
sys.path.insert(0, str(HERE.parent / "examples/fleet"))
from checkpoint import begin, record
from executor import advance
from handoff import assign, deliver, request as site_request

DIR = "/home/bench/core-pgo/move"
SERVERS = {"pgo1": "192.168.77.52", "pgo3": "192.168.77.54"}
WORKER = "pgo2"
SPARE = "pgo4"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def vm(*args, data=None):
    proc = subprocess.run(
        [VM, *args], input=data, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90
    )
    if proc.returncode:
        raise RuntimeError(f"fixture {args[0]} {args[1]} failed: {proc.stderr[-450:]}")
    return proc.stdout.strip()


def ssh(host, command, data=None):
    return vm("ssh", host, "set -eu; " + command, data=data)


def k(host, *args, data=None):
    require(host in SERVERS, "unknown site")
    return ssh(
        host,
        f"cd {DIR}; sudo ../kubectl --kubeconfig=admin --context=litek8s --cache-dir=cache "
        "--request-timeout=6s " + shlex.join(args),
        data,
    )


def node(host):
    rows = json.loads(k(host, "get", "nodes", "-o", "json"))["items"]
    require(all(row["metadata"]["name"] in (host, WORKER, SPARE) for row in rows), "unexpected Node")
    return next((row for row in rows if row["metadata"]["name"] == WORKER), None)


def install(build, spare=False):
    work = Path(os.environ["BENCH_WORK"])
    require(
        work.is_absolute() and "BENCH_LAN_PORT" in os.environ,
        "expected a private LAN and absolute work directory",
    )
    guests = (*SERVERS, WORKER, SPARE) if spare else (*SERVERS, WORKER)
    for host in guests:
        folder = work / "vms" / host
        require(
            folder.is_dir() and not (folder / "target").exists() and not os.getenv("BENCH_HOST_" + host),
            "only local disposable guests are allowed",
        )
    vm("lanhub-start")
    # Teach a newly started UDP switch each endpoint before enrollment.
    for host in SERVERS:
        ssh(host, "ping -c1 -W1 192.168.77.53 >/dev/null || true")
    for address in SERVERS.values():
        ssh(WORKER, f"ping -c2 -W1 {address} >/dev/null")
    for host in guests:
        ssh(
            host,
            f"test -x /home/bench/core-pgo/kubectl; ! pgrep -x litek8s >/dev/null || exit 1; mkdir -m700 {DIR}",
        )
        for name in ("litek8s", "litek8s-shim"):
            src = build / name
            sha = hashlib.sha256(src.read_bytes()).hexdigest()
            vm("scp", host, src, DIR + "/" + name)
            ssh(host, f"cd {DIR}; echo '{sha}  {name}' | sha256sum -c >/dev/null; chmod 755 {name}")
        vm("scp", host, HERE / "node/resource-sample.py", DIR + "/sample.py")


def start(host, args, unit):
    ssh(
        host,
        f"cd {DIR}; sudo systemd-run --quiet --unit={unit} --service-type=exec -p Delegate=yes "
        f"-E LITEK8S_HOME={DIR}/{unit}/home " + args,
    )


def usage(host, unit):
    return json.loads(
        ssh(
            host,
            f"cd {DIR}; pid=$(systemctl show -p MainPID --value {unit}); "
            """sudo python3 -c 'import json,sample,sys;print(json.dumps(sample.process(int(sys.argv[1]))))' "$pid" """,
        )
    )


def clusters():
    targets = {}
    for site, ip in SERVERS.items():
        start(
            site,
            f"{DIR}/litek8s apiserver --listen=0.0.0.0:6443 --node-name={site} --node-ip={ip} --tls-san={ip} "
            f"--data-dir={DIR}/api --node-dir={DIR}/node --runtime=crun --kubeconfig={DIR}/admin "
            "--cluster-dns=0.0.0.0:53 --authorization-mode=RBAC",
            "move-server",
        )
        ssh(
            site,
            f"cd {DIR}; for i in $(seq 1 70); do if sudo ../kubectl --kubeconfig=admin "
            "--context=litek8s --request-timeout=2s get --raw=/readyz 2>/dev/null | grep -qx ok; "
            "then exit 0; fi; sleep 0.4; done; exit 1",
        )
        cluster = k(site, "get", "ns", "kube-system", "-o", "jsonpath={.metadata.uid}")
        require(
            cluster and cluster not in targets and node(site) is None, "expected independent empty clusters"
        )
        targets[cluster] = site
    return targets


def join(site, step, machine):
    unit = f"move-{step}"
    ip = SERVERS[site]
    for server in SERVERS:
        require(node(server) is None, "worker is already registered")
    require(ssh(WORKER, "pgrep -x litek8s || true") == "", "worker is not standalone")
    # Only one node-scoped, short-lived invitation crosses the management channel.
    token = ssh(
        site,
        f"cd {DIR}; sudo env LITEK8S_HOME={DIR}/home ./litek8s server worker-enrollment "
        f"--data-dir=api --node={WORKER} --expires-in=120s --output={unit}.token >/dev/null; "
        f"sudo cat {unit}.token; sudo rm {unit}.token",
    )
    require("litek8s-worker-v1." in token and len(token.splitlines()) == 1, "missing scoped enrollment")
    ssh(
        WORKER,
        f"cd {DIR}; umask 077; mkdir -p {unit}/node/crun; ln -s /home/bench/core-pgo/images "
        f"{unit}/node/crun/images; cat >{unit}/join.env",
        "LITEK8S_TOKEN=" + token + "\n",
    )
    start(
        WORKER,
        f"-p EnvironmentFile={DIR}/{unit}/join.env {DIR}/litek8s agent --join=https://{ip}:6443 "
        f"--node-name={WORKER} --node-ip=192.168.77.53 --node-dir={DIR}/{unit}/node --runtime=crun",
        unit,
    )
    for _ in range(100):
        obj = node(site)
        if obj and any(
            c["type"] == "Ready" and c["status"] == "True"
            for c in obj.get("status", {}).get("conditions", [])
        ):
            break
        time.sleep(0.3)
    else:
        raise RuntimeError("worker did not join")
    ssh(
        WORKER,
        f"cd {DIR}/{unit}; sudo test -s node/worker-auth; sudo test -s node/node-password; rm join.env",
    )
    k(
        site,
        "annotate",
        "node",
        WORKER,
        "cluster.litek8s.dev/role=agent",
        "fleet.litek8s.dev/machine-id=" + machine,
    )
    return obj["metadata"]["uid"], unit


def leave(site, uid, unit):
    require(node(site)["metadata"]["uid"] == uid, "source Node changed")
    pods = json.loads(k(site, "get", "pods", "-A", "-o", "json"))["items"]
    require(not any(pod["spec"].get("nodeName") == WORKER for pod in pods), "nonempty worker requires drain")
    obj = node(site)
    require(obj["spec"]["unschedulable"] and obj["metadata"]["uid"] == uid, "cordon lost")
    ssh(WORKER, f"sudo systemctl stop {unit}; ! pgrep -x litek8s >/dev/null || exit 1")
    # The only writer is the disposable fixture. Bind removal to the previously observed UID.
    delete = {"apiVersion": "v1", "kind": "DeleteOptions", "preconditions": {"uid": uid}}
    k(site, "delete", "--raw=/api/v1/nodes/" + WORKER, "-f", "-", data=json.dumps(delete))
    require(node(site) is None, "registration not removed")
    # Use the original client state only for a negative membership check.
    check = """import http.client, json, ssl, sys
from pathlib import Path
tls = ssl.create_default_context(cafile='server-ca.pem')
with open('node-password') as f:
    password = f.read().strip()
conn = http.client.HTTPSConnection(sys.argv[1], 6443, timeout=5, context=tls)
conn.request('POST', '/apis/agent.litek8s.dev/v1/join', json.dumps({'node': 'pgo2'}),
             {'authorization': 'Bearer litek8s-worker-password-v1', 'x-litek8s-node': 'pgo2',
              'x-litek8s-node-password': password, 'content-type': 'application/json'})
response = conn.getresponse()
print(response.status)
"""
    code = ssh(WORKER, f"sudo sh -c 'cd {DIR}/{unit}/node; python3 - {SERVERS[site]}'", check)
    require(code == "403" and node(site) is None, "old worker credentials not refused")
    ssh(WORKER, f"cd {DIR}; sudo mv {unit} quarantined-{unit}; sudo chmod 700 quarantined-{unit}")
    # No workloads are present. Remove both fixture links before the next enrollment.
    ssh(
        WORKER,
        "sudo ip link delete litek8s-wg; sudo ip link delete litek8s0; "
        "! ip -4 route show | grep -Fq 10.42. || exit 1",
    )
    return int(code)


def spare_workload(site):
    ip = SERVERS[site]
    ssh(SPARE, f"ping -W1 -c2 {ip} >/dev/null")
    token = ssh(site, f"sudo cat {DIR}/api/agent-token")
    ssh(
        SPARE,
        f"cd {DIR}; umask 077; mkdir -p node/crun; ln -s /home/bench/core-pgo/images node/crun/images; "
        "cat >join.env",
        "LITEK8S_TOKEN=" + token + "\n",
    )
    start(
        SPARE,
        f"-p EnvironmentFile={DIR}/join.env {DIR}/litek8s agent --join=https://{ip}:6443 "
        f"--node-name={SPARE} --node-ip=192.168.77.55 --node-dir={DIR}/node --runtime=crun",
        "spare",
    )
    for _ in range(80):
        nodes = json.loads(k(site, "get", "nodes", "-o", "json"))["items"]
        if any(
            n["metadata"]["name"] == SPARE
            and any(
                c["type"] == "Ready" and c["status"] == "True"
                for c in n.get("status", {}).get("conditions", [])
            )
            for n in nodes
        ):
            break
        time.sleep(0.4)
    else:
        raise RuntimeError("spare failed to join")
    ssh(SPARE, f"rm {DIR}/join.env")
    k(site, "annotate", "node", SPARE, "cluster.litek8s.dev/role=agent", "--overwrite")
    for name in (site, SPARE):
        k(site, "cordon", name)
    labels = {"app": "move"}
    web = {
        "name": "web",
        "image": busybox_image(os.uname().machine),
        "imagePullPolicy": "Never",
        "command": ["httpd", "-f", "-p", "8080"],
        "readinessProbe": {"tcpSocket": {"port": 8080}, "periodSeconds": 1},
    }
    template = {
        "metadata": {"labels": labels},
        "spec": {"terminationGracePeriodSeconds": 1, "containers": [web]},
    }
    selector = {"matchLabels": labels}
    for group, kind, spec in [
        ("apps/v1", "Deployment", {"replicas": 1, "selector": selector, "template": template}),
        ("policy/v1", "PodDisruptionBudget", {"minAvailable": 1, "selector": selector}),
    ]:
        k(
            site,
            "create",
            "-f",
            "-",
            data=json.dumps({"apiVersion": group, "kind": kind, "metadata": {"name": "move"}, "spec": spec}),
        )
    wait_pod(site, WORKER)
    k(site, "uncordon", SPARE)


def wait_pod(site, worker):
    for _ in range(65):
        pods = json.loads(k(site, "get", "pods", "-l", "app=move", "-o", "json"))["items"]
        if (
            len(pods) == 1
            and pods[0]["spec"].get("nodeName") == worker
            and any(
                c["type"] == "Ready" and c["status"] == "True"
                for c in pods[0].get("status", {}).get("conditions", [])
            )
        ):
            return pods[0]["metadata"]
        time.sleep(0.3)
    raise RuntimeError("no healthy workload on " + worker)


def signing_keys(root, directory):
    """Two private clients. Only their public keys go to the site."""
    keys = {}
    with (directory / "managers").open("x") as signers:
        for manager in ("primary", "standby"):
            folder = root / manager
            folder.mkdir(mode=0o700)
            key = folder / "key"
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
            signers.write(manager + " " + key.with_suffix(".pub").read_text())
            keys[manager] = key
    return keys


def sign(keys, state):
    key = keys[state["authority"]["manager"]]
    request = site_request(state, int(time.time()))
    path = key.parent / request["revision"]
    with path.open("x") as stream:
        json.dump(request, stream)
    subprocess.run(["ssh-keygen", "-Y", "sign", "-q", "-f", key, "-n", "litek8s-fleet", path], check=True)
    return path, path.with_suffix(".sig")


def exercise(build, spare=False, clients=None):
    install(build, spare)
    sites = clusters()
    first, second = sites
    machine = ssh(WORKER, "cat /etc/machine-id")
    require(len(machine) == 32, "missing guest machine identity")
    directory = Path(os.environ["BENCH_WORK"]) / "manager"
    directory.mkdir(mode=0o700)
    keys = signing_keys(clients, directory) if clients else None
    inventory = {"machineId": machine, "nodeName": WORKER, "online": True, "membership": "standalone"}
    history, used = [], set()
    unit = None

    def assess(cluster, body):
        return json.loads(
            k(sites[cluster], "create", "--raw", PLANNER["PATH"], "-f", "-", data=json.dumps(body))
        )

    for index, destination in enumerate([first, second, first, "standalone"], 1):
        moving = spare and index == 2
        if moving:
            spare_workload(sites[first])
        now = time.time()
        inventory.update(confirmedAt=now, revision=index)
        params = (inventory, f"move-{index}", index, destination, now, 120, assess)
        step = {
            "sequence": index,
            "destination": sites.get(destination, "standalone"),
            "before": {site: usage(site, "move-server") for site in SERVERS},
        }
        member = inventory["membership"]
        if moving:
            blocked = PLANNER["plan"](*params)
            reply = blocked["assessments"][-1]
            require(
                blocked["next"] == "Hold"
                and reply["decision"] == "Defer"
                and reply["reason"] == "DisruptionBudget",
                "expected PDB rejection",
            )
            step["blocked"] = reply["reason"]
            require(not node(sites[first])["spec"].get("unschedulable"), "blocked move changed worker")
            k(sites[first], "delete", "pdb", "move")
        plan = PLANNER["plan"](*params)
        if member != "standalone":
            source, uid = sites[member["clusterId"]], member["nodeUid"]
            warning = plan["assessments"][-1]
            require(
                plan["next"] == "Hold"
                and warning["decision"] == "Warn"
                and warning["reason"] == "ReducedCapacity",
                "expected source warning",
            )
            require(not node(source)["spec"].get("unschedulable"), "preview cordoned the worker")
            plan = PLANNER["plan"](*params, acknowledge=warning["warningId"])
            require(plan["next"] == "RequestDrain", "source denied drain")
            step["warning"] = warning["reason"]
        state = record(directory, machine, lambda _: begin(plan, inventory, time.time()))
        step["commands"] = []

        def adapter(command, state):
            nonlocal unit
            phase = state["phase"]
            step["commands"].append([phase, command])
            require(command == "Apply" or phase == "Enrollment", "unexpected interrupted action")
            event = {k: state[k] for k in ("machineId", "operationId", "generation", "nodeName", "phase")}
            if phase == "Drain":
                require(node(source)["metadata"]["uid"] == uid, "source changed before drain")
                k(source, "cordon", WORKER)
                if moving:
                    old = wait_pod(source, WORKER)
                    evict = {
                        "kind": "Eviction",
                        "apiVersion": "policy/v1",
                        "metadata": {"namespace": "default", "name": old["name"]},
                        "deleteOptions": {"preconditions": {"uid": old["uid"]}},
                    }
                    k(
                        source,
                        "create",
                        "--raw",
                        "/api/v1/namespaces/default/pods/" + old["name"] + "/eviction",
                        "-f",
                        "-",
                        data=json.dumps(evict),
                    )
                    replacement = wait_pod(source, SPARE)
                    require(replacement["uid"] != old["uid"], "replacement did not change")
                    step.update(evicted=old["uid"], replaced=replacement["uid"])
                require(
                    not any(
                        p["spec"].get("nodeName") == WORKER
                        for p in json.loads(k(source, "get", "pods", "-A", "-o", "json"))["items"]
                    ),
                    "drain incomplete",
                )
                event.update(
                    clusterId=state["source"],
                    nodeUid=uid,
                    cordoned=node(source)["spec"]["unschedulable"],
                    drained=True,
                    replacementsReady=True,
                    storageSafe=True,
                )
            elif phase == "Release":
                step["oldCredentialStatus"] = leave(source, uid, unit)
                inventory.update(membership="standalone")
                event.update(
                    clusterId=state["source"],
                    nodeUid=uid,
                    agentStopped=True,
                    credentialsRevoked=True,
                    registrationRemoved=True,
                    routesRemoved=True,
                    volumesDetached=True,
                    dataIsolated=True,
                )
            elif phase == "Admission":
                request = plan["assessments"][0]["request"]
                require(
                    all(node(s) is None for s in SERVERS)
                    and not ssh(WORKER, "pgrep -x litek8s || true")
                    and assess(destination, request)["decision"] == "Accept",
                    "destination changed",
                )
                event.update(clusterId=destination, action="Join", standalone=True)
            else:
                require(phase == "Enrollment", "unexpected action")
                site = sites[destination]
                if command == "Apply":
                    join(site, index, machine)
                    # Simulate losing the reply after a real join. No UID has been recorded.
                    raise TimeoutError("injected lost reply")
                obj = node(site)
                unit = f"move-{index}"
                fresh = obj["metadata"]["uid"]
                require(
                    fresh
                    and fresh not in used
                    and obj["metadata"]["annotations"]["fleet.litek8s.dev/machine-id"] == machine
                    and any(
                        c["type"] == "Ready" and c["status"] == "True" for c in obj["status"]["conditions"]
                    ),
                    "missing healthy destination",
                )
                require(
                    assess(destination, plan["assessments"][0]["request"])["decision"] == "Refuse",
                    "duplicate join",
                )
                ssh(
                    WORKER,
                    "command -v crun; sudo ip link show litek8s-wg; sudo ip link show litek8s0; "
                    "sudo iptables-save -t mangle >/dev/null",
                )
                used.add(fresh)
                inventory.update(membership={"clusterId": destination, "nodeUid": fresh})
                step.update(worker=usage(WORKER, unit), uid=fresh)
                event.update(
                    clusterId=destination,
                    nodeUid=fresh,
                    role="worker",
                    ready=True,
                    runtimeReady=True,
                    networkReady=True,
                    policyReady=True,
                )
            event.update(confirmedAt=time.time(), online=True, decision="Accept")
            return dict(intent=state["intent"], result="Observed", event=event)

        # A second client reads the site journal through a new process on each
        # step. A delayed command for a past revision must never touch the host.
        def checkpoint():
            result = subprocess.check_output(
                [
                    sys.executable,
                    HERE.parent / "examples/fleet/executor.py",
                    directory,
                    machine,
                    plan["operationId"],
                    str(index),
                    "--status",
                ],
                timeout=10,
            )
            return json.loads(result)

        step["staleRequestsRejected"] = 0
        identity = directory, machine, plan["operationId"], index
        if keys:
            state = assign(*identity, checkpoint()["revision"], "fleet", "local", "primary")
            step["signedCommands"] = 0
        while state["phase"] != "Complete":
            observed = checkpoint()
            try:
                if keys:
                    step["signedCommands"] += 1
                    state = deliver(*identity, *sign(keys, observed["state"]), adapter)
                else:
                    state = advance(*identity, adapter, expected=observed["revision"])
            except TimeoutError as exc:
                require(str(exc) == "injected lost reply", "unexpected timeout")
                pending = checkpoint()
                state = pending["state"]
                require(state["phase"] == "Enrollment" and "intent" in state, "lost pending enrollment")
                if keys:
                    delayed = sign(keys, state)
                    state = assign(*identity, pending["revision"], "fleet", "local", "standby")
                    require(state["intent"] == pending["state"]["intent"], "handoff lost intent")
                    try:
                        deliver(*identity, *delayed, lambda *_: require(False, "former owner dispatched"))
                    except ValueError as error:
                        require(str(error) == "untrusted fleet", "unexpected handoff rejection")
                        step["formerOwnerRejected"] = True
                    else:
                        raise RuntimeError("former manager retained authority")
            try:
                advance(
                    directory,
                    machine,
                    plan["operationId"],
                    index,
                    lambda *_: require(False, "stale manager dispatched"),
                    expected=observed["revision"],
                )
            except ValueError as exc:
                require("checkpoint changed" in str(exc), "unexpected stale request failure")
                step["staleRequestsRejected"] += 1
            else:
                raise RuntimeError("stale request accepted")
        for cluster, site in sites.items():
            require((node(site) is not None) == (destination == cluster), "unexpected membership")
        step["after"] = {site: usage(site, "move-server") for site in SERVERS}
        history.append(step)
        print("Completed move", index, flush=True)
    return history


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vms", required=True, action="store_true")
    parser.add_argument("build", type=Path, help="directory containing litek8s and litek8s-shim")
    parser.add_argument("output", type=Path)
    parser.add_argument("--replacement", action="store_true", help="use pgo4 for a PDB and eviction drill")
    parser.add_argument("--handoff", action="store_true", help="change signing manager after a lost reply")
    cli = parser.parse_args()
    os.environ.update(
        LITEK8S_HOME=str(Path(os.environ["BENCH_WORK"]) / "home"),
        KUBECONFIG="/dev/null",
        DOCKER_HOST="unix:///unused",
    )
    require(not cli.output.exists(), "use a new output path")
    with tempfile.TemporaryDirectory() as clients:
        events = exercise(cli.build, cli.replacement, Path(clients) if cli.handoff else None)
    with cli.output.open("x") as stream:
        json.dump(
            {
                "binary": hashlib.sha256((cli.build / "litek8s").read_bytes()).hexdigest(),
                "clockTicks": int(ssh(WORKER, "getconf CLK_TCK")),
                "events": events,
            },
            stream,
            indent=2,
        )
    print(
        "PASS standalone to A to B to A to standalone, three distinct worker identities and revoked credentials"
    )
