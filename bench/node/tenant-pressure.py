"""Real cgroup v2 and tmpfs pressure with two tenants in a disposable guest."""

import base64
import hashlib
import http.client
import itertools
import json
import os
import runpy
import ssl
import subprocess
import sys
import time
from pathlib import Path

health = runpy.run_path(str(Path(__file__).with_name("rollout-health.py")))
request, obj, work = (health[k] for k in ("request", "obj", "work"))
SERVICE = "litek8s-apiserver"
BINARY = Path("/usr/local/bin/litek8s")
LOGS = Path("/var/lib/litek8s/node/logs")
PRESSURE = {"DiskPressure", "PIDPressure", "MemoryPressure"}
MIB = 1 << 20


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def deploy(tenant):
    request("/api/v1/namespaces", "POST", obj("Namespace", tenant, {}))
    prefix = f"/api/v1/namespaces/{tenant}"
    request(
        prefix + "/persistentvolumeclaims",
        "POST",
        obj(
            "PersistentVolumeClaim",
            "ledger",
            {
                "storageClassName": "local-path",
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Mi"}},
            },
        ),
    )
    pod = work["pod_spec"]("Never")
    pod["automountServiceAccountToken"] = False
    pod["volumes"] = [{"name": "data", "persistentVolumeClaim": {"claimName": "ledger"}}]
    web = pod["containers"][0]
    web["volumeMounts"] = [{"name": "data", "mountPath": "/www"}]
    web["command"][-1] = (
        f"test ! -e /www/index.html; echo {tenant} >/www/index.html; sync; exec httpd -f -p 8080 -h /www"
    )
    if tenant == "burst":
        del web["resources"]
    path = f"/api/v1/namespaces/{tenant}/pods"
    request(path, "POST", obj("Pod", "web", pod))
    work["wait_for"](lambda: work["ready"](request(path + "/web")), 35)
    return request(path + "/web")


def reader(tenant):
    prefix = f"/api/v1/namespaces/{tenant}/serviceaccounts"
    request(prefix, "POST", {"apiVersion": "v1", "kind": "ServiceAccount", "metadata": {"name": "reader"}})
    group = "rbac.authorization.k8s.io"
    url = f"/apis/{group}/v1/namespaces/{tenant}"
    base = {"apiVersion": group + "/v1", "metadata": {"name": "reader"}}
    request(
        url + "/roles",
        "POST",
        dict(
            base,
            kind="Role",
            rules=[
                {
                    "apiGroups": [""],
                    "resources": ["persistentvolumeclaims"],
                    "verbs": ["get"],
                }
            ],
        ),
    )
    request(
        url + "/rolebindings",
        "POST",
        dict(
            base,
            kind="RoleBinding",
            roleRef={"apiGroup": group, "kind": "Role", "name": "reader"},
            subjects=[{"kind": "ServiceAccount", "namespace": tenant, "name": "reader"}],
        ),
    )
    return request(
        prefix + "/reader/token",
        "POST",
        {
            "apiVersion": "authentication.k8s.io/v1",
            "kind": "TokenRequest",
            "spec": {"expirationSeconds": 600},
        },
    )["status"]["token"]


def access(readers):
    # Use only the public CA. Loading the test administrator's client
    # certificate here would invalidate the negative authorization check.
    ca = next(
        line.split(":", 1)[1]
        for line in Path("/root/litek8s.kubeconfig").read_text().splitlines()
        if line.strip().startswith("certificate-authority-data:")
    )
    tls = ssl.create_default_context(cadata=base64.b64decode(ca).decode())
    volumes = {}
    for tenant, token in readers.items():
        for target in readers:
            conn = http.client.HTTPSConnection("127.0.0.1", 6443, context=tls, timeout=4)
            try:
                conn.request(
                    "GET",
                    f"/api/v1/namespaces/{target}/persistentvolumeclaims/ledger",
                    headers={"Authorization": "Bearer " + token},
                )
                response = conn.getresponse()
                require(
                    response.status == (200 if tenant == target else 403),
                    f"unexpected {tenant} to {target} claim access ({response.status})",
                )
                if tenant == target:
                    claim = json.load(response)
                    require(claim["status"]["phase"] == "Bound", "unbound ledger")
                    volumes[tenant] = claim["spec"]["volumeName"]
            finally:
                conn.close()
    require(len(set(volumes.values())) == 2, "shared tenant volume")
    return volumes


def restrict(tenant, other):
    cmd = [
        "kubectl",
        "--kubeconfig=/root/litek8s.kubeconfig",
        "--context=litek8s",
        "-n",
        tenant,
        "exec",
        "web",
        "--",
        "sh",
        "-ec",
    ]
    url = f"http://{other['status']['podIP']}:8080"
    # Distinguish a denied connection from exec, shell or image failures.
    script = f"wget -qO- -T 2 http://127.0.0.1:8080; wget -qO- -T 1 {url} || echo denied"

    def fetch():
        return subprocess.check_output([*cmd, script], timeout=8, text=True).splitlines()

    require(fetch() == [tenant, other["metadata"]["namespace"]], "missing cross-tenant control")
    request(
        f"/apis/networking.k8s.io/v1/namespaces/{tenant}/networkpolicies",
        "POST",
        obj(
            "NetworkPolicy",
            "local-only",
            {"podSelector": {}, "policyTypes": ["Egress"], "egress": [{"to": [{"podSelector": {}}]}]},
            version="networking.k8s.io/v1",
        ),
    )
    work["wait_for"](lambda: fetch() == [tenant, "denied"], 12)


def pressure():
    status = request("/api/v1/nodes/pgo1")["status"]
    signals = {c["type"]: c["status"] for c in status["conditions"] if c["type"] in PRESSURE}
    require(set(signals) == PRESSURE, "missing pressure conditions")
    return signals


def visit(pod, tenant):
    conn = http.client.HTTPConnection(pod["status"]["podIP"], 8080, timeout=1)
    try:
        conn.request("GET", "/")
        response = conn.getresponse()
        require(
            response.status == 200 and response.read(60).strip() == tenant.encode(), "wrong tenant response"
        )
    finally:
        conn.close()


def main():
    require(
        os.getuid() == 0 and sys.argv[1:] == ["--disposable-vm"] and not request("/api/v1/pods")["items"],
        "expected an empty disposable guest",
    )
    require(
        os.uname().nodename == "pgo1"
        and LOGS.is_mount()
        and subprocess.check_output(["findmnt", "-n", "-o", "FSTYPE", str(LOGS)]).strip() == b"tmpfs"
        and os.statvfs(LOGS).f_blocks * os.statvfs(LOGS).f_frsize == 96 * MIB,
        "expected a dedicated 96 MiB scratch filesystem",
    )
    prop = health["sample"]["property_of"]
    pid = int(prop(SERVICE, "MainPID"))
    group = Path("/sys/fs/cgroup/system.slice/litek8s-apiserver.service")
    require(
        pid > 1
        and Path(f"/proc/{pid}/exe").samefile(BINARY)
        and str(pid) in (group / "cgroup.procs").read_text().split(),
        "unexpected server cgroup",
    )
    steady = deploy("steady")
    burst = deploy("burst")
    visit(steady, "steady")
    visit(burst, "burst")
    readers = {tenant: reader(tenant) for tenant in ("steady", "burst")}
    before = access(readers)
    restrict("steady", burst)
    restrict("burst", steady)
    require(set(pressure().values()) == {"False"}, "guest started under pressure")
    limits = {
        k: int((group / (k + ".current")).read_text()) + headroom
        for k, headroom in (("memory", 24 * MIB), ("pids", 24))
    }
    old = {k: (group / (k + ".max")).read_text().strip() for k in limits}
    samples, events, checks = [], [], []
    start = time.monotonic()

    def record():
        visit(steady, "steady")
        checks.append(time.monotonic() - start)
        pids = [pid, *map(int, health["SHIMS"].read_text().split())]
        try:
            point = health["counters"](pids)
        except (FileNotFoundError, ProcessLookupError):
            return
        signals = pressure()
        if not events or events[-1]["conditions"] != signals:
            events.append({"time": time.monotonic() - start, "conditions": signals})
            print(events[-1], file=sys.stderr)
        samples.append(point)

    def until(check, seconds):
        limit = time.monotonic() + seconds
        while time.monotonic() < limit:
            record()
            if check():
                return
            time.sleep(0.5)
        raise RuntimeError(f"pressure transition timed out: {events}")

    # Limit only this service, leaving the guest, SSH and test driver independent.
    # Use real allocated pages on a private mount. Never fill a host filesystem.
    fill = LOGS / "pressure.bin"
    try:
        with fill.open("xb") as file:
            os.posix_fallocate(file.fileno(), 0, 40 * MIB)
        for key, value in limits.items():
            (group / (key + ".max")).write_text(str(value))
        until(lambda: set(events[-1]["conditions"].values()) == {"True"}, 30)
        require(access(readers) == before, "changed claim during pressure")
        until(lambda: request("/api/v1/namespaces/burst/pods/web")["status"].get("reason") == "Evicted", 25)
        evicted = time.monotonic() - start
    finally:
        for key, value in old.items():
            (group / (key + ".max")).write_text(value)
        fill.unlink(missing_ok=True)
    until(lambda: set(events[-1]["conditions"].values()) == {"False"}, 100)
    after = request("/api/v1/namespaces/steady/pods/web")
    require(access(readers) == before, "changed claim after recovery")
    require(max(b - a for a, b in itertools.pairwise(checks)) < 2, "gap in availability checks")
    require(
        steady["metadata"]["uid"] == after["metadata"]["uid"]
        and work["ready"](after)
        and after["status"]["containerStatuses"][0]["restartCount"] == 0,
        "neighbor restarted",
    )
    require(pid == int(prop(SERVICE, "MainPID")) and len(samples) >= 110, "incomplete server evidence")
    print(
        json.dumps(
            {
                "binary": hashlib.sha256(BINARY.read_bytes()).hexdigest(),
                "ticks": os.sysconf("SC_CLK_TCK"),
                "limits": limits,
                "samples": samples,
                "evicted_s": evicted,
                "events": events,
                "checks": checks,
                "volumes": before,
                "cross_namespace_denials": 6,
                "blocked_peer_directions": 2,
            }
        )
    )


if __name__ == "__main__":
    main()
