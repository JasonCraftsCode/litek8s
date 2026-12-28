"""Exercise a private route's Service, DNS, class ownership and rollout in an empty guest."""

import copy
import hashlib
import http.client
import json
import os
import runpy
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path

from tunnel import publish

HERE = Path(__file__).resolve().parent
work = runpy.run_path(str(HERE / "resource-workload.py"))
sample = runpy.run_path(str(HERE / "resource-sample.py"))
request, obj, wait = (work[k] for k in ("request", "obj", "wait_for"))
SERVICES = "/api/v1/namespaces/default/services"
DEPLOYMENTS = "/apis/apps/v1/namespaces/default/deployments"
INGRESSES = "/apis/networking.k8s.io/v1/namespaces/default/ingresses"
HOST = "trial.example.test"
LABEL = {"app": "private-origin"}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def template(version):
    spec = work["pod_spec"]("Never")
    web = spec["containers"][0]
    web["command"] = [
        "sh",
        "-ec",
        r"""
mkdir -p /www/cgi-bin
echo VERSION >/www/index.html
cat >/www/cgi-bin/stream <<'EOF'
#!/bin/sh
printf 'Content-Type: text/plain\r\n\r\n'
echo first
sleep 2
echo last
EOF
chmod +x /www/cgi-bin/stream
exec httpd -f -p 8080 -h /www
""".replace("VERSION", version),
    ]
    spec["terminationGracePeriodSeconds"] = 8
    # Keep established connections alive while the endpoints are withdrawn.
    web["lifecycle"] = {"preStop": {"exec": {"command": ["sleep", "3"]}}}
    return {"metadata": {"labels": {**LABEL, "version": version}}, "spec": spec}


def main():
    require(
        os.getuid() == 0 and sys.argv[1:] == ["--disposable-vm"] and not request("/api/v1/pods")["items"],
        "need empty disposable VM",
    )
    pid = int(sample["property_of"]("litek8s-apiserver", "MainPID"))
    dep = obj(
        "Deployment",
        "origin",
        {
            "replicas": 2,
            "selector": {"matchLabels": LABEL},
            "strategy": {"type": "RollingUpdate", "rollingUpdate": {"maxSurge": 1, "maxUnavailable": 0}},
            "template": template("one"),
        },
        version="apps/v1",
    )
    request(DEPLOYMENTS, "POST", dep)

    def ready(version):
        pods = request(work["PODS"])["items"]
        return len(pods) == 2 and all(
            work["ready"](p) and p["metadata"]["labels"]["version"] == version for p in pods
        )

    wait(lambda: ready("one"), 45)
    spec = {"selector": LABEL, "ports": [{"name": "http", "port": 80, "targetPort": 8080}]}
    svc = request(SERVICES, "POST", obj("Service", "origin", spec))
    external = request(
        SERVICES,
        "POST",
        obj("Service", "managed", dict(spec, type="LoadBalancer", loadBalancerClass="external.example.test/edge")),
    )
    status = {"loadBalancer": {"ingress": [{"ip": "192.0.2.42"}]}}
    external["status"] = status
    request(SERVICES + "/managed/status", "PUT", external)
    paths = [
        {"path": "/", "pathType": "Prefix", "backend": {"service": {"name": "origin", "port": {"name": "http"}}}}
    ]
    ing = request(
        INGRESSES,
        "POST",
        obj(
            "Ingress",
            "private",
            {"ingressClassName": "litek8s-tunnel", "rules": [{"host": HOST, "http": {"paths": paths}}]},
            version="networking.k8s.io/v1",
        ),
    )
    grants = {HOST: {"namespace": "default", "ingressUid": ing["metadata"]["uid"]}}

    def snapshot():
        return request(SERVICES)["items"] + request(INGRESSES)["items"]

    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp) / "routes.json"
        publish(target, grants, snapshot())
        initial = target.read_bytes()
        origin = urllib.parse.urlsplit(json.loads(initial)["ingress"][0]["service"])
        require(origin.hostname == "origin.default.svc.cluster.local" and origin.port == 80, "unexpected origin")
        pod = request(work["PODS"])["items"][0]["metadata"]["name"]
        result = subprocess.check_output(
            [
                "kubectl",
                "--kubeconfig=/root/litek8s.kubeconfig",
                "--context=litek8s",
                "exec",
                pod,
                "--",
                "nslookup",
                origin.hostname,
            ],
            timeout=15,
        )
        ip = svc["spec"]["clusterIP"]
        require(ip.encode() in result, "cluster DNS returned a different Service")

        def connect(path):
            c = http.client.HTTPConnection(ip, origin.port, timeout=4)
            c.request("GET", path, headers={"Host": HOST})
            reply = c.getresponse()
            require(reply.status == 200, "unhealthy origin")
            return c, reply

        def fetch():
            c, reply = connect("/index.html")
            try:
                return reply.read(64).decode().strip()
            finally:
                c.close()

        # DNS registration can precede the first Service forwarding update.
        def reachable():
            try:
                return fetch() == "one"
            except (OSError, http.client.HTTPException):
                return False

        wait(reachable, 30)
        client, stream = connect("/cgi-bin/stream")
        require(stream.readline(32) == b"first\n", "stream did not start")
        dep = request(DEPLOYMENTS + "/origin")
        dep["spec"]["template"] = template("two")
        request(DEPLOYMENTS + "/origin", "PUT", dep)
        before = sample["process"](pid)
        start = time.monotonic()
        seen = {"one": 0, "two": 0}
        failed = 0
        while time.monotonic() - start < 50:
            try:
                seen[fetch()] += 1
            except (OSError, http.client.HTTPException):
                failed += 1
            if seen["two"] >= 10 and ready("two"):
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("rollout failed")
        require(stream.read(64) == b"last\n", "stream lost across rollout")
        client.close()
        bad = copy.deepcopy(ing)
        bad["spec"]["rules"][0]["host"] = "unapproved.example.test"
        try:
            publish(target, grants, [svc, bad])
        except ValueError:
            pass
        else:
            raise RuntimeError("unapproved route accepted")
        require(target.read_bytes() == initial and fetch() == "two", "lost last valid route")
        require(request(SERVICES + "/managed")["status"] == status, "overwrote externally owned status")
        require(failed == 0, "HTTP failures during update: " + str(failed))
        after = sample["process"](pid)
        require(before["start_ticks"] == after["start_ticks"], "API process restarted")
        print(
            json.dumps(
                dict(
                    binary=hashlib.sha256(Path(f"/proc/{pid}/exe").read_bytes()).hexdigest(),
                    http=seen,
                    failed=failed,
                    dns=True,
                    stream=True,
                    foreign_status=True,
                    stale_grant_denied=True,
                    seconds=time.monotonic() - start,
                    ticks=os.sysconf("SC_CLK_TCK"),
                    before=before,
                    after=after,
                )
            )
        )


if __name__ == "__main__":
    main()
