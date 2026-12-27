"""Disposable resource-trial guest only. Restart crun, restore WAL and remount a PVC."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import time
import urllib.request

from probe import kube_tls

HERE = Path(__file__).resolve().parent
work = runpy.run_path(str(HERE / "resource-workload.py"))
sampler = runpy.run_path(str(HERE / "resource-sample.py"))
request, obj, wait = work["request"], work["obj"], work["wait_for"]
STATE = Path("/var/lib/litek8s")
API = STATE / "api"
BACKUP = STATE / "trial-restore"
UNIT = "litek8s-apiserver"
SHIMS = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs")
CLAIMS = "/api/v1/namespaces/default/persistentvolumeclaims"
PODS = work["PODS"]
BINARY = Path("/usr/local/bin/litek8s")
CONFIG = Path("/etc/systemd/system/litek8s-apiserver.service")


def service(action):
    subprocess.run(["systemctl", action, UNIT], check=True, timeout=45)
    if action != "start":
        return
    kube_tls.cache_clear()

    def online():
        try:
            return any(work["ready"](n) for n in request("/api/v1/nodes")["items"])
        except OSError:
            kube_tls.cache_clear()
            return False
    wait(online, 60)


def pod(name, command, expected, *, receipts=False):
    spec = work["pod_spec"]("Never")
    web = spec["containers"][0]
    web["volumeMounts"] = [{"name": "data", "mountPath": "/www"}]
    web["command"] = ["sh", "-ec", command + "; exec httpd -f -p 8080 -h /www"]
    spec["volumes"] = [{"name": "data", "persistentVolumeClaim": {"claimName": "ledger"}}]
    if receipts:
        spec["volumes"].append({"name": "receipts", "persistentVolumeClaim": {"claimName": "receipts"}})
        web["volumeMounts"].append({"name": "receipts", "mountPath": "/receipts"})
    request(PODS, "POST", obj("Pod", name, spec))
    return observe(name, expected)


def observe(name, expected):
    endpoint = PODS + "/" + name
    wait(lambda: work["ready"](request(endpoint)), 60)
    data = request(endpoint)
    status, = data["status"]["containerStatuses"]
    ip = data["status"]["podIP"]
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(
            f"http://{ip}:8080/index.html", timeout=5) as response:
        if response.status != 200 or response.read(1024) != expected:
            raise RuntimeError("unexpected application response")
    shim, = map(int, SHIMS.read_text().split())
    if Path("/proc", str(shim), "cmdline").read_bytes().split(b"\0")[1:2] != [b"crun-shim"]:
        raise RuntimeError("unexpected monitor")
    monitor = sampler["process"](shim)
    pid = int(sampler["property_of"](UNIT, "MainPID"))
    if not status["containerID"] or status["restartCount"] or pid <= 1:
        raise RuntimeError("unexpected container restart or missing identity")
    sha = subprocess.check_output(["sha256sum", f"/proc/{pid}/exe"], text=True).split()[0]
    return {"pod": data["metadata"]["uid"], "container": status["containerID"], "binary": sha,
            "server": sampler["process"](pid), "monitor": monitor}


def main():
    if (os.environ.get("LITEK8S_DISPOSABLE_VOLUME_TRIAL") != "1" or not CONFIG.is_file()
            or "--node-name=kubecrun " not in CONFIG.read_text() or f"--data-dir={API} " not in CONFIG.read_text()
            or request("/api/v1/pods")["items"] or request("/api/v1/persistentvolumes")["items"]
            or request(CLAIMS)["items"]):
        raise RuntimeError("expected empty disposable single-node fixture")
    BACKUP.mkdir(mode=0o700)
    claim = request(CLAIMS, "POST", obj("PersistentVolumeClaim", "ledger", {
        "storageClassName": "local-path", "accessModes": ["ReadWriteOnce"],
        "resources": {"requests": {"storage": "1Mi"}}}))
    data = os.urandom(32).hex()
    expected = data.encode()
    before = pod("writer", f"printf %s {data} > /www/index.html; sync", expected)
    pv = request(CLAIMS + "/ledger")["spec"]["volumeName"]
    volume = request("/api/v1/persistentvolumes/" + pv)
    root = STATE / "node/crun/volumes" / ("litek8s-pv-" + pv)
    file = root / "index.html"
    if (root.resolve() != root or "/" in pv or file.read_bytes() != expected
            or volume["spec"]["claimRef"]["uid"] != claim["metadata"]["uid"]):
        raise RuntimeError("volume binding mismatch")
    service("stop")
    # Switch the unit back to the candidate, leaving the old resident shim running.
    override = Path("/run/systemd/system/litek8s-apiserver.service.d/previous.conf")
    upgrade = override.is_file()
    if upgrade:
        override.unlink()
        subprocess.run(["systemctl", "daemon-reload"], check=True, timeout=30)
    service("start")
    after = observe("writer", expected)
    if (before["server"]["pid"] == after["server"]["pid"]
            or any(before[key] != after[key] for key in ("pod", "container"))
            or any(before["monitor"][key] != after["monitor"][key] for key in ("pid", "start_ticks"))):
        raise RuntimeError("failed to adopt the live container and monitor")
    request(PODS + "/writer", "DELETE")
    wait(lambda: not request(PODS)["items"] and not SHIMS.read_text().strip(), 45)
    service("stop")

    def cli(action, *args):
        output = subprocess.check_output([BINARY, "server", "recovery", action, *args], timeout=60,
                                         env={**os.environ, "LITEK8S_HOME": str(STATE / "home")})
        return json.loads(output)

    inventory = cli("inventory", "--data-dir", API)
    key = BACKUP / "key"
    key.write_bytes(os.urandom(32))
    key.chmod(0o600)
    plan = BACKUP / "plan.json"
    plan.write_text(json.dumps({
        "revision": inventory["revision"], "ca_sha256": inventory["ca_sha256"],
        "configuration": str(CONFIG), "last_write": 1, "applications": {},
        "volumes": {pv: {"path": str(file), "volume_uid": volume["metadata"]["uid"],
                         "point": "1", "reader": "busybox", "format": "text"}}}))
    options = ["--set", BACKUP / "set", "--key-file", key]
    manifest = cli("export", "--data-dir", API, "--quiesced", "--plan", plan, *options)
    if manifest != cli("verify", *options):
        raise RuntimeError("recovery manifest changed")
    # Quarantine the original WAL, PKI and mounted data outside their live paths.
    API.rename(BACKUP / "old-api")
    root.rename(BACKUP / "old-volume")
    started = time.monotonic()
    staged = BACKUP / "staged"
    cli("restore", "--fenced", "--output", staged, *options)
    (staged / "server").rename(API)
    root.mkdir()
    (staged / "volumes" / pv).rename(file)
    service("start")
    if (request(CLAIMS + "/ledger")["metadata"]["uid"] != claim["metadata"]["uid"]
            or request("/api/v1/persistentvolumes/" + pv)["metadata"]["uid"] != volume["metadata"]["uid"]):
        raise RuntimeError("restored PV or claim identity changed")
    restored = pod("reader", "test -s /www/index.html", expected)
    if restored["container"] == before["container"] or restored["pod"] == before["pod"]:
        raise RuntimeError("expected fresh Pod after recovery")
    print(json.dumps({"before": before, "adopted": after, "restored": restored, "upgrade": upgrade,
                      "restore_to_http_seconds": time.monotonic() - started,
                      "acknowledged": 1, "recovered": 1, "payload_sha256": hashlib.sha256(expected).hexdigest()}))


if __name__ == "__main__":
    main()
