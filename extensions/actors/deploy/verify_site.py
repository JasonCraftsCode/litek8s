#!/usr/bin/env python3
"""Render operator-only certificates' RBAC and verifier configuration offline."""
import argparse
import base64
import ipaddress
import json
from pathlib import Path
import re
import ssl
import sys
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
from render import COORDINATOR, JOBS, RBAC, RUNNER, SYSTEM, obj, render, require, unique

MEDIATOR = "actors-site-verifier"
INSPECTOR = "actors-site-inspector"
FULL = ["get", "list", "watch", "patch", "update", "delete"]
ROOT = "/etc/litek8s-actors-verifier"
DATA = "/var/lib/litek8s-actors-verifier"


def binding(name, user, rules, namespace=None):
    prefix = "" if namespace else "Cluster"
    role = prefix + "Role"
    yield obj(role, name, namespace, RBAC, rules=rules)
    yield obj(role + "Binding", name, namespace, RBAC,
              subjects=[{"kind": "User", "apiGroup": RBAC.split("/")[0], "name": user}],
              roleRef={"kind": role, "apiGroup": RBAC.split("/")[0], "name": name})


def rule(group, resource, verbs, names=None):
    r = {"apiGroups": [group], "resources": [resource], "verbs": verbs}
    if names is not None:
        require(names and all(names), "empty resourceNames would permit every name")
        r["resourceNames"] = names
    return r


def hook(ca):
    name = "actors-runner-guard"
    return obj("ValidatingWebhookConfiguration", name, version="admissionregistration.k8s.io/v1", webhooks=[{
        "name": "runner.actors.litek8s.dev",
        "clientConfig": {"url": "https://127.0.0.1:19443/validate", "caBundle": base64.b64encode(ca).decode()},
        "failurePolicy": "Fail", "matchPolicy": "Exact", "timeoutSeconds": 4, "sideEffects": "None",
        "admissionReviewVersions": ["v1"],
        "matchConditions": [{"name": "runner", "expression":
                             f"request.userInfo.username == 'system:serviceaccount:{SYSTEM}:{RUNNER}' && request.namespace == '{JOBS}'"}],
        "rules": [{"operations": ["CREATE", "UPDATE", "DELETE"], "apiGroups": [group],
                   "apiVersions": ["v1"], "resources": [kind]} for group, kind in [("batch", "jobs"), ("", "serviceaccounts")]],
    }])


def grants(placement, imports):
    names = sorted({"kube-system", JOBS} | {p["namespace"] for p in imports})
    yield from binding(MEDIATOR, MEDIATOR, [
        rule("", "namespaces", ["get"], names),
        rule("", "nodes", ["get"], [placement["node"]]),
        rule("authorization.k8s.io", "subjectaccessreviews", ["create"]),
        rule("admissionregistration.k8s.io", "validatingwebhookconfigurations", ["get"], ["actors-runner-guard"]),
    ])
    yield from binding(MEDIATOR, MEDIATOR, [rule("", "configmaps", ["get", "patch"], ["actors-host-evidence"])], SYSTEM)
    yield from binding(MEDIATOR, MEDIATOR, [
        rule("batch", "jobs", ["get"]), rule("", "serviceaccounts", ["get"]), rule("", "pods", FULL)
    ], JOBS)
    yield from binding(INSPECTOR, INSPECTOR, [rule("", "pods", ["get", "list"])], JOBS)
    for ns in sorted({p["namespace"] for p in imports}):
        selected = [p for p in imports if p["namespace"] == ns]
        yield from binding(INSPECTOR, INSPECTOR, [rule("", "pods", ["get"], [p["name"] for p in selected])], ns)
        rules = []
        for level, verbs in (("readOnly", FULL[:3]), ("fullControl", FULL)):
            allowed = [p["name"] for p in selected if p["access"] == level]
            if allowed:
                rules.append(rule("", "pods", verbs, allowed))
        # A final removal requires deleting any old binding and Role. Output
        # explicit empty rules, never an empty name filter.
        yield from binding(MEDIATOR, MEDIATOR, rules, ns)


def settings(site, operator, ca):
    render(site, "trusted-http")
    p = site["placement"]
    expected = {"nodeUid", "human", "administrator", "kubernetes", "imports", "host"}
    require(set(operator) == expected, "unexpected operator properties")
    for key in ("nodeUid", "human", "administrator"):
        require(re.fullmatch(r"[A-Za-z0-9._/-]{1,128}", operator[key]) and not operator[key].startswith("replace-"),
                "unenrolled " + key)
    host = operator["host"]
    require(set(host) == {"serverPidFile", "serverSha256", "runtimeRoot", "podsDirectory", "egressConfig", "nft"},
            "unexpected host properties")
    require(re.fullmatch("[a-f0-9]{64}", host["serverSha256"]), "invalid server build pin")
    for key, path in host.items():
        if key != "serverSha256":
            require(Path(path).is_absolute() and ".." not in Path(path).parts, "absolute host path required")
    api = urlsplit(operator["kubernetes"])
    require(api.scheme == "https" and api.port and api.hostname and ipaddress.ip_address(api.hostname).is_loopback
            and not api.username and not api.password and not api.query and not api.fragment and api.path in ("", "/"),
            "expected a loopback HTTPS Kubernetes origin")
    imports, selected = operator["imports"], set()
    for pod in imports:
        require(set(pod) == {"clusterUid", "namespace", "namespaceUid", "name", "uid", "access"} and
                pod["clusterUid"] == p["clusterUid"] and pod["namespace"] not in (JOBS, SYSTEM, "default", "actors-inventory")
                and not pod["namespace"].startswith("kube-") and
                pod["access"] in ("none", "readOnly", "fullControl") and
                all(re.fullmatch(r"[A-Za-z0-9-][A-Za-z0-9_.-]{0,252}", pod[k])
                    for k in ("namespace", "name", "uid", "namespaceUid")), "invalid exact Pod selection")
        location = (pod["namespace"], pod["name"])
        require(location not in selected, "duplicate Pod selection")
        selected.add(location)
    webhook = hook(ca)
    resources = [obj("ConfigMap", "actors-host-evidence", SYSTEM, data={"proofs.json": "{}"}),
                 webhook, *grants(p, imports)]

    def endpoint(origin, purpose, ca_name):
        return {"url": origin, "ca": f"{ROOT}/{ca_name}-ca.pem", "identity": f"{ROOT}/{purpose}-client.pem"}

    config = {
        "placement": p, "nodeUid": operator["nodeUid"], "administrator": operator["administrator"],
        "owner": {"tenant": site["tenant"], "human": operator["human"]},
        "database": DATA + "/grants.db", "socket": DATA + "/control.sock",
        "cluster": endpoint(operator["kubernetes"], "verifier", "kubernetes"),
        "inspector": endpoint(operator["kubernetes"], "inspector", "kubernetes"),
        "coordinator": endpoint("https://" + COORDINATOR, "coordinator", "coordinator"),
        "signingKey": ROOT + "/verifier-key.pem", "keyId": "site-1", "verifierKeys": ROOT + "/verifier-jwks.json",
        "webhook": ROOT + "/webhook.json", "webhookCert": ROOT + "/webhook.pem", "webhookKey": ROOT + "/webhook-key.pem",
        "hostConfig": ROOT + "/host.json", "hostProbe": ROOT + "/verify_host.py",
        "approvedImports": [{k: v for k, v in pod.items() if k != "access"} for pod in imports],
    }
    return {"operator.json": {"apiVersion": "v1", "kind": "List", "items": resources}, "verifier.json": config,
            "webhook.json": webhook,
            "host.json": dict(host, placement=p, gatewayCa=ROOT + "/gateway-ca.pem", imageApproval=ROOT + "/image.json")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("site", "operator", "webhook-ca", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    ca = args.webhook_ca.read_bytes()
    trust = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    trust.load_verify_locations(cadata=ca.decode("ascii"))
    require(trust.get_ca_certs(), "expected webhook CA certificate")
    plans = settings(json.loads(args.site.read_bytes(), object_pairs_hook=unique),
                     json.loads(args.operator.read_bytes(), object_pairs_hook=unique), ca)
    args.out.mkdir(mode=0o700)
    for filename, plan in plans.items():
        (args.out / filename).write_text(json.dumps(plan, indent=2) + "\n")


if __name__ == "__main__":
    try:
        main()
    except (KeyError, TypeError, ValueError, OSError) as exc:
        sys.exit("refusing verifier configuration: " + str(exc))
