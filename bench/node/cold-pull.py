"""Exercise a TLS registry and a cold worker on an isolated two-guest LAN."""

import base64
import hashlib
import json
import os
import runpy
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = Path("/var/lib/litek8s/cold")
IP = "192.168.77.52"
HOST = IP + ":5500"
SAMPLE = runpy.run_path(str(HERE / "resource-sample.py"))
SHIMS = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs")


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def prepare():
    # Locally publish before switching the same Distribution data directory to TLS on the private LAN.
    fixtures = runpy.run_path(str(HERE / "platform-services.py"))
    require(
        hashlib.sha256((HERE / "registry").read_bytes()).hexdigest() == fixtures["TOOLS"]["registry"],
        "unrecognized registry",
    )
    amd64 = fixtures["ARCH"] == "amd64"
    layer = HERE / "images/l" / ("97e4ece8f8a4d01b" if amd64 else "6d0cc19a6875e48b")
    names = (
        "bin/busybox",
        "lib/libc.so.6",
        "lib/libm.so.6",
        "lib/libresolv.so.2",
        "lib/libpthread.so.0",
    )
    files = [(layer / name, name) for name in names]
    if amd64:
        files.append((layer / "lib/ld-linux-x86-64.so.2", "lib64/ld-linux-x86-64.so.2"))
    else:
        files.append((layer / "lib/ld-linux-aarch64.so.1", "lib/ld-linux-aarch64.so.1"))
    pin = fixtures["oci"](ROOT / "image", b"cold\n", files)
    with fixtures["registry"](ROOT, "storage") as client:
        fixtures["publish"](ROOT / "image", client, pin)
        auth = client.authorization.removeprefix("Basic ")
        (ROOT / "pull.json").write_text(json.dumps({"auths": {HOST: {"auth": auth}}}))
    (ROOT / "pin").write_text(pin)

    # Separate issuer and server certificates. Only the public issuer goes to the worker.
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=ROOT, check=True, stderr=subprocess.DEVNULL)

    openssl(
        "req",
        "-new",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=trial issuer",
        "-keyout",
        "issuer.key",
        "-out",
        "issuer.pem",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    openssl(
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=trial",
        "-keyout",
        "server.key",
        "-out",
        "server.csr",
    )
    (ROOT / "extensions").write_text(f"subjectAltName=IP:{IP}\nextendedKeyUsage=serverAuth\n")
    openssl(
        "x509",
        "-req",
        "-in",
        "server.csr",
        "-CA",
        "issuer.pem",
        "-CAkey",
        "issuer.key",
        "-CAcreateserial",
        "-out",
        "server.pem",
        "-days",
        "1",
        "-extfile",
        "extensions",
    )
    config = json.loads((ROOT / "storage.yaml").read_text())
    config["http"] = {
        "addr": HOST,
        "tls": {
            "certificate": str(ROOT / "server.pem"),
            "key": str(ROOT / "server.key"),
        },
    }
    (ROOT / "tls.yaml").write_text(json.dumps(config))
    print(json.dumps({"configs": {HOST: {"tls": {"ca": (ROOT / "issuer.pem").read_text()}}}}))


def measure():
    pid = int(SAMPLE["property_of"]("litek8s-cold", "MainPID"))
    require(
        Path("/proc", str(pid), "exe").samefile("/usr/local/bin/litek8s"),
        "unexpected main process",
    )
    shims = SHIMS.read_text().split() if SHIMS.exists() else []
    for shim in shims:
        require(
            Path("/proc", shim, "cmdline").read_bytes().split(b"\0")[1:2] == [b"crun-shim"],
            "unexpected monitor",
        )
    return {
        "main": SAMPLE["process"](pid),
        "monitors": [SAMPLE["process"](int(s)) for s in shims],
    }


def probe():
    work = runpy.run_path(str(HERE / "resource-workload.py"))
    request, wait, pods = (work[k] for k in ("request", "wait_for", "PODS"))
    pin = (ROOT / "pin").read_text()
    ref = HOST + "/trial/web@" + pin

    def launch(name, private):
        spec = {
            "nodeName": "pgo2",
            "containers": [
                {
                    "name": "app",
                    "image": ref,
                    "imagePullPolicy": "Always",
                    "command": [
                        "/bin/busybox",
                        "sh",
                        "-ec",
                        'read x </version; test "$x" = cold; exec /bin/busybox sleep 300',
                    ],
                    "readinessProbe": {
                        "exec": {"command": ["/bin/busybox", "test", "-s", "/version"]},
                        "periodSeconds": 1,
                    },
                }
            ],
        }
        if private:
            spec["imagePullSecrets"] = [{"name": "private"}]
        request(pods, "POST", work["obj"]("Pod", name, spec))

    def denied():
        pod = request(pods + "/anonymous")
        for c in pod.get("status", {}).get("containerStatuses", []):
            require("running" not in c["state"], "anonymous container ran")
            state = c["state"].get("waiting", {})
            if state.get("reason") in ("ErrImagePull", "ImagePullBackOff"):
                require(
                    "requires authentication" in state["message"],
                    "unexpected denial " + state["message"][:210],
                )
                return True

    start = time.monotonic()
    launch("anonymous", False)
    wait(denied, 20)
    request(pods + "/anonymous", "DELETE", {})
    wait(lambda: not request(pods)["items"], 20)
    secret = base64.b64encode((ROOT / "pull.json").read_bytes()).decode()
    request(
        "/api/v1/namespaces/default/secrets",
        "POST",
        {
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "private"},
            "type": "kubernetes.io/dockerconfigjson",
            "data": {".dockerconfigjson": secret},
        },
    )
    submitted = time.monotonic()
    launch("authorized", True)

    def running():
        pod = request(pods + "/authorized")
        if work["ready"](pod):
            return pod
        for c in pod.get("status", {}).get("containerStatuses", []):
            state = c["state"].get("waiting", {})
            require(
                state.get("reason") not in ("ErrImagePull", "ImagePullBackOff"),
                "authenticated pull failed " + state.get("message", "")[:180],
            )

    pod = wait(running, 40)
    end = time.monotonic()
    status = pod["status"]["containerStatuses"][0]
    require(
        pod["spec"]["nodeName"] == "pgo2" and status["ready"] and status["containerID"].startswith("crun://"),
        "wrong container or node",
    )
    return {
        "manifest": pin,
        "denied_anonymous": True,
        "node": "pgo2",
        "ready_s": end - submitted,
        "trial_s": end - start,
        "uid": pod["metadata"]["uid"],
    }


def main():
    require(
        sys.argv[1:2] == ["--disposable-vm"] and os.geteuid() == 0 and ROOT.is_dir(),
        "expected private guest",
    )
    os.umask(0o077)
    mode = sys.argv[2]
    if mode == "prepare":
        prepare()
    elif mode == "before":
        point = measure()
        require(not point["monitors"], "expected no workloads")
        if not (ROOT / "pin").exists():
            cache = ROOT / "node/crun/images"
            require(
                not cache.is_symlink() and not list(cache.glob("l/*")) and not (cache / "refs.json").exists(),
                "worker cache already populated",
            )
        (ROOT / "before").write_text(json.dumps(point["main"]))
    elif mode == "probe":
        result = probe()
        (ROOT / "result").write_text(json.dumps(result))
    elif mode == "after":
        worker = not (ROOT / "pin").exists()
        point = measure()
        require(len(point["monitors"]) == int(worker), "unexpected monitor count")
        report = {
            "before": json.loads((ROOT / "before").read_text()),
            "after": point["main"],
            "monitors": point["monitors"],
            "ticks": os.sysconf("SC_CLK_TCK"),
            "binary": hashlib.sha256(Path("/usr/local/bin/litek8s").read_bytes()).hexdigest(),
        }
        if worker:
            refs = json.loads((ROOT / "node/crun/images/refs.json").read_text())["images"]
            require(len(refs) == 1, "expected one new cached image")
            report["cached"] = next(iter(refs.values()))["manifest"]
        else:
            report.update(json.loads((ROOT / "result").read_text()))
        print(json.dumps(report))
    else:
        raise ValueError(mode)


if __name__ == "__main__":
    main()
