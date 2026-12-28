"""Exercise the bundled kernel mesh under traffic. Use four disposable PGO guests with wg(8)."""

import argparse
import hashlib
import json
import os
import runpy
import shlex
import time
from pathlib import Path

from node.probe import busybox_image

HERE = Path(__file__).resolve().parent
fixture = runpy.run_path(str(HERE / "spec16-worker-move.py"))
vm, ssh, require = (fixture[k] for k in ("vm", "ssh", "require"))
NODES = {f"pgo{i}": f"192.168.77.{51 + i}" for i in range(1, 5)}
ENDS = ("pgo2", "pgo3")
BASE = "/var/lib/litek8s/relay"
IMAGE = busybox_image(os.uname().machine)


def k(*args, data=None):
    return ssh(
        "pgo1",
        f"sudo /usr/local/bin/kubectl --kubeconfig={BASE}/admin --context=litek8s "
        f"--cache-dir={BASE}/cache --request-timeout=6s " + shlex.join(args),
        data,
    )


def setup(build):
    work = Path(os.environ["BENCH_WORK"])
    require(
        work.is_absolute()
        and os.environ.get("BENCH_LAN_PORT")
        and not any(key.startswith("BENCH_HOST_") for key in os.environ),
        "local private network required",
    )
    for n in NODES:
        folder = work / "vms" / n
        require((folder / "qemu.pid").exists() and not (folder / "target").exists(), "only disposable guests")
    vm("lanhub-start")
    for n in NODES:
        ssh(n, f"test ! -e {BASE}; command -v wg; test -d core-pgo/images; ping -W1 -c1 {NODES['pgo1']} || true")
        for name in ("litek8s", "litek8s-shim"):
            digest = hashlib.sha256((build / name).read_bytes()).hexdigest()
            ssh(n, f"echo '{digest}  /usr/local/bin/{name}' | sha256sum -c")
        vm("scp", n, HERE / "node/resource-sample.py", "core-pgo/sample.py")
    for n, ip in NODES.items():
        ssh(
            n,
            f"sudo mkdir -m700 {BASE}; sudo mkdir -p {BASE}/node/crun; "
            f"sudo ln -s /home/bench/core-pgo/images {BASE}/node/crun/images",
        )
        if n == "pgo1":
            args = f"apiserver --listen=0.0.0.0:6443 --data-dir={BASE}/api --kubeconfig={BASE}/admin --tls-san={ip}"
        else:
            ssh(n, f"ping -W1 -c2 {NODES['pgo1']} >/dev/null")
            token = ssh("pgo1", f"sudo cat {BASE}/api/agent-token")
            ssh(
                n,
                "sudo install -m600 /dev/null /run/relay.env; sudo tee /run/relay.env >/dev/null",
                "LITEK8S_TOKEN=" + token + "\n",
            )
            args = "agent --join=https://192.168.77.52:6443"
        extra = "" if n == "pgo1" else "-p EnvironmentFile=/run/relay.env"
        ssh(
            n,
            f"sudo systemd-run --unit=relay -p Delegate=yes {extra} -E LITEK8S_HOME={BASE}/home "
            f"/usr/local/bin/litek8s {args} --node-dir={BASE}/node --node-name={n} --node-ip={ip} --runtime=crun",
        )
        for _ in range(60):
            try:
                if k("get", "node", n, "-o", "name") == "node/" + n:
                    break
            except RuntimeError:
                pass
            time.sleep(0.5)
        else:
            raise RuntimeError("failed registration " + n)
        if extra:
            ssh(n, "sudo rm /run/relay.env")
    k("label", "nodes", "pgo1", "pgo4", "litek8s.dev/relay=true", "--overwrite")
    for n in ENDS:
        web = r"""mkdir -p /www/cgi-bin
printf '#!/bin/sh\nprintf "Content-Type: text/plain\\r\\n\\r\\n%%s" "$REMOTE_ADDR"\n' >/www/cgi-bin/ip
chmod +x /www/cgi-bin/ip
exec httpd -f -p 8080 -h /www"""
        obj = {
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": n},
            "spec": {
                "nodeName": n,
                "containers": [
                    {
                        "name": "web",
                        "image": IMAGE,
                        "imagePullPolicy": "Never",
                        "command": ["sh", "-ec", web],
                        "readinessProbe": {"tcpSocket": {"port": 8080}, "periodSeconds": 1},
                    }
                ],
            },
        }
        k("create", "-f", "-", data=json.dumps(obj))
    k("wait", "--for=condition=Ready", "pod", "--all", "--timeout=45s")


def facts():
    nodes = json.loads(k("get", "nodes", "-o", "json"))["items"]
    prefixes = {n["metadata"]["name"]: n["spec"]["podCIDR"] for n in nodes}
    keys = {ssh(n, "sudo wg show litek8s-wg public-key"): n for n in NODES}
    ips = {p["metadata"]["name"]: p["status"]["podIP"] for p in json.loads(k("get", "pods", "-o", "json"))["items"]}
    require(set(prefixes) == set(NODES) and len(keys) == 4 and set(ips) == set(ENDS), "incomplete mesh")
    return prefixes, keys, ips


def owner(n, prefix, keys, allow_missing=False):
    data = ssh(n, "sudo wg show litek8s-wg allowed-ips")
    matches = [keys[line.split()[0]] for line in data.splitlines() if prefix in line.split()[1:]]
    if not matches and allow_missing:
        return None
    require(len(matches) == 1, "missing or duplicate prefix owner")
    return matches[0]


def change(a, b, block):
    for src, dst in ((a, b), (b, a)):
        port = int(ssh(dst, "sudo wg show litek8s-wg listen-port"))
        ssh(src, f"sudo iptables {'-I' if block else '-D'} OUTPUT -d {NODES[dst]} -p udp --dport {port} -j DROP")


def sample():
    cmd = """cd core-pgo; sudo python3 - <<'PY'
import json, sample, time
from pathlib import Path
pid = int(sample.property_of("relay", "MainPID"))
file = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs")
pids = [pid]+(list(map(int,file.read_text().split())) if file.exists() else [])
stamp = time.monotonic_ns()
print(json.dumps([dict(sample.process(p), sample_ns=stamp) for p in pids]))
PY"""
    return {n: json.loads(ssh(n, cmd)) for n in NODES}


def trial(fixed=False):
    prefixes, keys, ips = facts()
    left, right = ENDS
    for src, dst in (ENDS, ENDS[::-1]):
        cmd = f"""set -eu
ns=$(sudo find /run/netns -name 'litek8s-*')
test "$(echo "$ns"|wc -l)" = 1
cd core-pgo
cat >probe-relay.py <<'PY'
import http.client, time
for i in range(1400):
    start=time.monotonic()
    conn=http.client.HTTPConnection("{ips[dst]}",8080,timeout=.45)
    try:
        conn.request("GET","/cgi-bin/ip")
        resp=conn.getresponse()
        if resp.status!=200 or resp.read(128) not in (b"{ips[src]}", b"[::ffff:{ips[src]}]"):
            print("wrong-source", flush=True)
            break
        ok=1
    except (OSError,http.client.HTTPException):
        ok=0
    finally:
        conn.close()
    print(start, ok, time.monotonic()-start, flush=True)
    time.sleep(max(0,.25+start-time.monotonic()))
PY
sudo systemd-run --unit=traffic -p StandardOutput=file:/run/traffic.log /usr/bin/nsenter --net="$ns" -- /usr/bin/python3 "$PWD/probe-relay.py"
"""
        ssh(src, cmd)

    def checkpoint(label, allowed, timeout):
        start = time.monotonic()
        mark = None
        while time.monotonic() - start < timeout:
            a = owner(left, prefixes[right], keys, fixed)
            b = owner(right, prefixes[left], keys, fixed)
            want = int(label != "withdrawn")
            if (a, b) not in allowed:
                mark = None
            elif mark is None:
                # Results logged before the owner changed cannot demonstrate
                # recovery. Wait for four new probes in each direction.
                mark = {n: int(ssh(n, "wc -l </run/traffic.log")) for n in ENDS}
            elif all(
                ssh(n, f"tail -n +{mark[n]+1} /run/traffic.log|tail -4|grep -c ' {want} ' || true") == "4"
                for n in ENDS
            ):
                break
            time.sleep(1)
        else:
            raise RuntimeError(f"{label} timed out with {a}, {b}")
        result = dict(phase=label, owners=[a, b], elapsed_s=time.monotonic() - start, usage=sample())
        if fixed:
            for n in ENDS:
                configured = sorted(keys[key] for key in ssh(n, "sudo wg show litek8s-wg peers").splitlines())
                expected = set(NODES) - {n} if allowed == direct else hubs
                require(set(configured) == expected, f"{label}: incorrect kernel peers on {n}")
                result.setdefault("peers", {})[n] = configured
        print(label, a, b, result["elapsed_s"], flush=True)
        return result

    direct = {(right, left)}
    hubs = {"pgo1", "pgo4"}
    stages = [checkpoint("direct", direct, 25)]
    time.sleep(10)
    role = "litek8s.dev.node-restriction.kubernetes.io/wireguard-role"
    if fixed:
        k("label", "nodes", *sorted(hubs), role + "=hub")
        k("label", "nodes", *ENDS, role + "=spoke")
        stages.append(checkpoint("hub", {("pgo1", "pgo1")}, 55))
    else:
        change(left, right, True)
        stages.append(checkpoint("relay", {(h, h) for h in hubs}, 90))
    active = stages[-1]["owners"][0]
    (standby,) = hubs - {active}
    change(left, active, True)
    stages.append(checkpoint("standby", {(standby, standby)}, 90))
    if fixed:
        # The original direct link remains healthy throughout. Losing both
        # hubs must leave neither a direct peer nor a working bypass route.
        change(left, standby, True)
        stages.append(checkpoint("withdrawn", {(None, None)}, 75))
        change(left, active, False)
        stages.append(checkpoint("restored", {(active, active)}, 75))
        change(left, standby, False)
        k("label", "nodes", "--all", role + "-")
    else:
        change(left, active, False)
        change(left, right, False)
    stages.append(checkpoint("direct-again", direct, 155))
    traffic = {}
    for n in ENDS:
        rows = ssh(n, "sudo systemctl stop traffic; cat /run/traffic.log").splitlines()
        points = [(float(t), int(ok), float(lat)) for t, ok, lat in (r.split() for r in rows)]
        good = [t for t, ok, _ in points if ok]
        require(len(good) >= 30 and len(good) < len(rows) and points[-1][1] == 1,
                f"incomplete traffic on {n}: {len(good)}/{len(rows)}, last probes {points[-4:]}")
        traffic[n] = dict(
            sent=len(rows),
            received=len(good),
            max_gap_s=max(b - a for a, b in zip(good, good[1:])),
            p99_ms=1000 * sorted(lat for _, ok, lat in points if ok)[int(0.99 * len(good))],
        )
    return dict(stages=stages, traffic=traffic, ticks=int(ssh(left, "getconf CLK_TCK")))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vms", required=True, action="store_true")
    parser.add_argument("--hub", action="store_true")
    parser.add_argument("build", type=Path)
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    require(not args.evidence.exists(), "use fresh evidence file")
    setup(args.build)
    result = trial(args.hub)
    result["binary"] = hashlib.sha256((args.build / "litek8s").read_bytes()).hexdigest()
    with args.evidence.open("x") as out:
        json.dump(result, out, indent=2)
