"""Check namespace-scoped cache authorization in a fresh, disposable Linux guest."""

import hashlib
import json
import os
import runpy
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
D = Path("/var/lib/litek8s/grants")
work = runpy.run_path(str(HERE / "resource-workload.py"))
sample = runpy.run_path(str(HERE / "resource-sample.py"))
request, obj, wait = (work[k] for k in ("request", "obj", "wait_for"))
ROOT = "/api/v1/namespaces"
IMAGE = work["IMAGE"]


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def run(*cmd):
    return subprocess.check_output(cmd, cwd=D, timeout=25)


def stage(ns, name, allow):
    path = ROOT + "/" + ns + "/pods"
    request(path, "POST", obj("Pod", name, work["pod_spec"]("Never")))

    def ready():
        pod = request(path + "/" + name)
        status = pod.get("status", {})
        states = status.get("containerStatuses", [])
        if allow:
            return work["ready"](pod)
        require(
            not any(item.get("containerID") or "running" in item["state"] for item in states),
            "unauthorized cached image started",
        )
        return any(
            "no current image grant" in item["state"].get("waiting", {}).get("message", "") for item in states
        )

    wait(ready, 25)
    return request(path + "/" + name)["metadata"]["uid"]


def main():
    require(
        os.getuid() == 0 and sys.argv[1:] == ["--disposable-vm"] and not Path("/root/litek8s.kubeconfig").exists(),
        "fresh disposable guest required",
    )
    os.umask(0o077)
    D.mkdir(mode=0o700)
    (D / "node/crun").mkdir(parents=True)
    (D / "node/crun/images").symlink_to(HERE / "images")
    run("openssl", "genpkey", "-algorithm", "Ed25519", "-out", "key")
    signer = run("openssl", "pkey", "-in", "key", "-pubout", "-outform", "DER")[-32:].hex()
    expires = int(time.time()) + 600

    def sign(grants, version):
        policy = D / (version + ".json")
        policy.write_text(json.dumps(dict(revision=version, expires=expires, signer=signer, grants=grants)))
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "key", "-in", policy, "-out", version + ".sig")
        pin = "sha256:" + hashlib.sha256(policy.read_bytes()).hexdigest()
        (D / "next").write_text(json.dumps(dict(policy=policy.name, keys=[signer], pin=pin)))
        (D / "next").replace(D / "root")

    sign([], "initial")
    run(
        "systemd-run",
        "--unit=grants",
        "-p",
        "Delegate=yes",
        "-E",
        "LITEK8S_IMAGE_TRUST=" + str(D / "root"),
        "-E",
        "LITEK8S_HOME=" + str(D / "home"),
        "/usr/local/bin/litek8s",
        "apiserver",
        "--listen=127.0.0.1:6443",
        "--kubeconfig=/root/litek8s.kubeconfig",
        "--data-dir",
        D / "data",
        "--node-dir",
        D / "node",
        "--runtime=crun",
    )

    def online():
        try:
            return any(work["ready"](n) for n in request("/api/v1/nodes")["items"])
        except OSError:
            return False

    wait(online, 40)
    pid = int(sample["property_of"]("grants", "MainPID"))
    before = sample["process"](pid)

    def create(name):
        ns = request(ROOT, "POST", obj("Namespace", name, {}))
        return ns["metadata"]["uid"]

    uid = create("trusted")
    create("other")
    sas = ROOT + "/trusted/serviceaccounts"
    wait(lambda: any(sa["metadata"]["name"] == "default" for sa in request(sas)["items"]), 10)
    grant = dict(
        cluster=request(ROOT + "/kube-system")["metadata"]["uid"],
        namespace_uid=uid,
        service_account_uid=request(sas + "/default")["metadata"]["uid"],
        repository=IMAGE.split("@")[0],
        digest=IMAGE.split("@")[1],
        revision="allow",
        expires=expires,
        preloaded=True,
    )
    sign([grant], "allow")
    first = stage("trusted", "warm", True)
    stage("other", "denied", False)
    sign([], "revoked")
    stage("trusted", "revoked", False)
    item = request(ROOT + "/trusted/pods/warm")
    require(work["ready"](item) and item["metadata"]["uid"] == first, "running container changed")
    (shim,) = map(int, Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs").read_text().split())
    monitor = sample["process"](shim)
    request(ROOT + "/trusted", "DELETE", {})
    wait(lambda: all(n["metadata"]["name"] != "trusted" for n in request(ROOT)["items"]), 45)
    require(create("trusted") != uid, "namespace UID reused")
    sign([grant], "allow")
    stage("trusted", "stale", False)
    after = sample["process"](pid)
    require(before["start_ticks"] == after["start_ticks"], "server changed")
    print(
        json.dumps(
            dict(
                binary=hashlib.sha256(Path(f"/proc/{pid}/exe").read_bytes()).hexdigest(),
                image=IMAGE,
                before=before,
                monitor=monitor,
                after=after,
                ticks=os.sysconf("SC_CLK_TCK"),
                denied=["other_namespace", "revoked", "recreated_namespace"],
            )
        )
    )


if __name__ == "__main__":
    main()
