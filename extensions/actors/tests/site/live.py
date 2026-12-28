#!/usr/bin/env python3
"""Verify a disposable, already installed site. No deployment or deletion."""
import argparse
import http.client
import json
import ssl
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy"))
from render import JOBS, LABEL, RUNNER, STOCK, SYSTEM, render, require, unique


def actor_read(url, certs, identity, path):
    parts = urlsplit(url)
    require(parts.scheme == "https" and parts.hostname and not parts.username and not parts.password
            and not parts.query and not parts.fragment and parts.path in ("", "/"), "expected private HTTPS origin")
    context = ssl.create_default_context(cafile=str(certs / "server-ca.pem"))
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.load_cert_chain(certs / (identity + ".pem"))
    conn = http.client.HTTPSConnection(parts.hostname, parts.port or 443, timeout=8, context=context)
    try:
        conn.request("GET", "/v1alpha1/" + path)
        response = conn.getresponse()
        data = response.read(65537)
        require(len(data) <= 65536, "oversized response")
        return response.status, json.loads(data, object_pairs_hook=unique)
    finally:
        conn.close()


def check_pod(pod, deployment):
    actual = pod["spec"]
    expected = deployment["spec"]["template"]["spec"]
    require(pod["status"]["phase"] == "Running"
            and any(v["type"] == "Ready" and v["status"] == "True" for v in pod["status"]["conditions"]),
            "expected one ready Pod")
    require(actual["automountServiceAccountToken"] is False
            and actual["serviceAccountName"] == expected["serviceAccountName"]
            and not any(actual.get(k) for k in ("initContainers", "ephemeralContainers", "hostNetwork", "hostPID", "hostIPC"))
            and len(actual["containers"]) == 1, "unexpected Pod privilege or identity")
    app, plan = actual["containers"][0], expected["containers"][0]
    require(app["image"] == plan["image"] and app["args"] == plan["args"]
            and app["securityContext"] == plan["securityContext"] and not app.get("command")
            and not app.get("env") and not app.get("envFrom"), "effective workload mutation")
    require(actual["volumes"] == expected["volumes"]
            and app["volumeMounts"] == plan["volumeMounts"], "unexpected projected access")


def runner_permissions():
    yield "get", "namespaces/" + JOBS, None, True
    yield "get", "namespaces/kube-system", None, True
    yield "get", "namespaces/default", None, False
    yield "create", "selfsubjectaccessreviews.authorization.k8s.io", None, True
    for verb in ("create", "get", "list", "watch", "patch", "delete"):
        yield verb, "jobs.batch", JOBS, True
    for verb in ("create", "get", "delete"):
        yield verb, "serviceaccounts", JOBS, True
    # The trusted cluster adapter mediates individual Pod requests. A runner
    # with direct namespace-level access would bypass UID and grant checks.
    for verb in ("get", "list", "watch", "patch", "update", "delete", "deletecollection"):
        yield verb, "pods", JOBS, False
    for ns in (SYSTEM, JOBS):
        for verb, resource in (("get", "secrets"), ("list", "secrets"), ("watch", "secrets"),
                               ("get", "configmaps"), ("list", "configmaps"), ("watch", "configmaps"),
                               ("create", "pods"), ("get", "pods/log"),
                               ("create", "pods/exec"), ("create", "pods/portforward"),
                               ("create", "serviceaccounts/token"), ("create", "roles.rbac.authorization.k8s.io"),
                               ("patch", "deployments.apps"), ("get", "services/proxy")):
            yield verb, resource, ns, False
    yield "create", "jobs.batch", SYSTEM, False
    yield "patch", "namespaces/" + JOBS, None, False
    yield "impersonate", "users", None, False


class Cluster:
    def __init__(self, args):
        self.cmd = ["kubectl", "--kubeconfig", str(args.kubeconfig), "--request-timeout=10s"]
        require(self.query("config", "current-context") == args.context, "wrong fixture context")
        self.cmd.extend(["--context", args.context])
        require(self.get("namespace", "kube-system")["metadata"]["uid"] == args.cluster_uid, "wrong cluster UID")

    def query(self, *words, access=False):
        result = subprocess.run(self.cmd + list(words), timeout=15, text=True, capture_output=True, check=False)
        reply = result.stdout.strip()
        if access and (result.returncode, reply) in ((0, "yes"), (1, "no")):
            return reply == "yes"
        require(not access and result.returncode == 0, "cluster probe failed")
        return reply

    def get(self, *words):
        return json.loads(self.query("get", *words, "-o", "json"), object_pairs_hook=unique)

    def check_runner(self):
        for verb, resource, ns, allowed in runner_permissions():
            params = ["auth", "can-i", verb, f"--as=system:serviceaccount:{SYSTEM}:{RUNNER}",
                      "--as-group=system:serviceaccounts", "--as-group=system:serviceaccounts:actors-system",
                      "--as-group=system:authenticated"]
            if ns:
                params.extend(["--namespace", ns])
            if ns and "/" in resource:
                resource, sub = resource.split("/", 1)
                params.append("--subresource=" + sub)
            actual = self.query(*params, resource, access=True)
            require(actual == allowed, f"unexpected {verb} permission for {resource} in {ns}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=["management", "trusted-http"])
    parser.add_argument("--kubeconfig", required=True, type=Path)
    parser.add_argument("--context", required=True)
    parser.add_argument("--cluster-uid", required=True)
    parser.add_argument("--operator-certs", required=True, type=Path)
    parser.add_argument("--url", required=True)
    parser.add_argument("--site", required=True, type=Path)
    args = parser.parse_args()
    site = json.loads(args.site.read_text(), object_pairs_hook=unique)
    objects = render(site, args.profile)["items"]
    cluster = Cluster(args)
    if args.profile == "trusted-http":
        require(args.cluster_uid == site["placement"]["clusterUid"], "wrong runner cluster")
        require(cluster.get("namespace", JOBS)["metadata"]["uid"] == site["placement"]["namespaceUid"],
                "job namespace replaced")
        objects.extend(render(site, "inventory")["items"])
        cluster.check_runner()
    expected = []
    for obj in objects:
        name = obj["metadata"]["name"]
        ns = obj["metadata"].get("namespace")
        if obj["kind"] == "Deployment":
            expected.append(name)
            labels = obj["spec"]["selector"]["matchLabels"]
            pods = cluster.get("pods", "-n", ns, "-l", LABEL + "=" + labels[LABEL])["items"]
            require(len(pods) == 1, "missing or ambiguous application Pod")
            check_pod(pods[0], obj)
        if obj["kind"] == "PersistentVolumeClaim":
            pvc = cluster.get("pvc", name, "-n", ns)
            require(pvc["status"]["phase"] == "Bound"
                    and pvc["spec"]["storageClassName"] == site["encryptedStorageClass"], "unexpected journal volume")
        if obj["kind"] == "Service":
            svc = cluster.get("service", name, "-n", ns)["spec"]
            require(svc["type"] == "ClusterIP" and not svc.get("externalIPs")
                    and [v["port"] for v in svc["ports"]] == [v["port"] for v in obj["spec"]["ports"]],
                    "unexpected Service exposure")
    actual = [v["metadata"]["name"] for v in cluster.get("deployments", "-n", SYSTEM)["items"]]
    require(sorted(actual) == sorted(n for n in expected if n != "actors-inventory"), "unexpected deployment set")
    status, integrations = actor_read(args.url, args.operator_certs, "operator", "integrations")
    require(status == 200 and integrations["profile"] == args.profile, "profile disagreement")
    if args.profile == "trusted-http":
        require(integrations.get("inProcessExecution") is True, "missing in-process execution")
    status, _ = actor_read(args.url, args.operator_certs, "requester", "assignments")
    require(status in (403, 404), "internal method reachable on the client Service")
    status, _ = actor_read(args.url, args.operator_certs, "unassigned", "requests")
    require(status == 403, "unassigned identity reached the inbox")
    print(json.dumps({"profile": args.profile, "context": args.context, "clusterUid": args.cluster_uid,
                      "observedDeployments": expected, "accessAndPlacement": "passed"}))


if __name__ == "__main__":
    main()
