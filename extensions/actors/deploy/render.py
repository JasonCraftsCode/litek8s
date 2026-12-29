#!/usr/bin/env python3
"""Read-only planner and Kubernetes List renderer. Never reads a kubeconfig."""

import argparse
import hashlib
import ipaddress
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gateway_config

SYSTEM = "actors-system"
RUNNER = "litek8s-actors-runner"
JOBS = "actors-jobs"
STOCK = "actors-inventory"
TLS = "/etc/actors/tls"
DATA = "/var/lib/actors"
COORDINATOR = "actors-internal.actors-system.svc:9443"
INVENTORY = "inventory.actors-inventory.svc:8443"
LABEL = "actors.litek8s.dev/role"
RBAC = "rbac.authorization.k8s.io/v1"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    d = dict(pairs)
    require(len(d) == len(pairs), "duplicate configuration key")
    return d


def pinned(image):
    require(re.fullmatch(r"[a-z0-9.-]+(:[0-9]+)?/[a-z0-9_./-]+@sha256:[0-9a-f]{64}", image)
            and "." in image.split("/")[0] and not any(part in ("", ".", "..") for part in image.split("/")),
            "expected an explicit registry and pinned sha256 image")


def obj(kind, name, namespace=None, version="v1", **fields):
    metadata = {"name": name}
    if namespace:
        metadata["namespace"] = namespace
    return {"apiVersion": version, "kind": kind, "metadata": metadata, **fields}


def namespace(name):
    ns = obj("Namespace", name)
    ns["metadata"]["labels"] = {"pod-security.kubernetes.io/enforce": "restricted"}
    return ns


def service(role, ns, name, port):
    return obj("Service", name, ns, spec={
        "type": "ClusterIP", "selector": {LABEL: role},
        "ports": [{"name": "https", "port": port, "targetPort": port}],
    })


def application(site, role, config, ns=SYSTEM, *, persistent=False, internal=False):
    name = "actors-" + role
    settings = json.dumps(config, sort_keys=True, separators=(",", ":"))
    account = RUNNER if internal else name
    yield obj("ServiceAccount", account, ns, automountServiceAccountToken=False)
    yield obj("ConfigMap", name, ns, data={"config.json": settings})
    volumes, mounts = [], []

    def mount(key, path, source, readonly=True):
        volumes.append({"name": key, **source})
        mounts.append({"name": key, "mountPath": path, "readOnly": readonly})

    mount("config", "/etc/actors/config.json", {"configMap": {"name": name}})
    mounts[-1]["subPath"] = "config.json"
    mount("tls", TLS, {"secret": {"secretName": name + "-tls", "defaultMode": 0o440}})
    if persistent:
        yield obj("PersistentVolumeClaim", name, ns, spec={
            "accessModes": ["ReadWriteOnce"], "storageClassName": site["encryptedStorageClass"],
            "resources": {"requests": {"storage": "1Gi"}},
        })
        mount("data", DATA, {"persistentVolumeClaim": {"claimName": name}}, False)
    if internal:
        mount("kubernetes", "/var/run/secrets/kubernetes.io/serviceaccount", {"projected": {
            "defaultMode": 0o440,
            "sources": [
                {"serviceAccountToken": {"path": "token", "expirationSeconds": 600,
                                          "audience": "https://kubernetes.default.svc.cluster.local"}},
                {"configMap": {"name": "kube-root-ca.crt", "items": [{"key": "ca.crt", "path": "ca.crt"}]}},
                {"downwardAPI": {"items": [{"path": "namespace", "fieldRef": {"fieldPath": "metadata.namespace"}}]}},
            ],
        }})
        mount("evidence", "/etc/host-evidence", {"configMap": {"name": "actors-host-evidence"}})
    gateway = role == "agentgateway"
    port = 9443 if gateway else 8443
    ports = [] if role == "supervise" else [{"name": "https", "containerPort": port}]
    if internal:
        ports.extend([{"name": "internal", "containerPort": 9443}, {"name": "gateway", "containerPort": 19444}])
    container = {
        "name": role, "image": site["gatewayImage" if gateway else "image"],
        "args": (["-f"] if gateway else [role, "--config"]) + ["/etc/actors/config.json"],
        "resources": {"requests": {"cpu": "10m", "memory": "16Mi"},
                      "limits": {"cpu": "1", "memory": "128Mi", "ephemeral-storage": "32Mi"}},
        "securityContext": {"readOnlyRootFilesystem": True, "allowPrivilegeEscalation": False,
                            "capabilities": {"drop": ["ALL"]}},
        "volumeMounts": mounts, "ports": ports,
    }
    # No unauthenticated HTTP health path. The TCP probe checks only listener
    # availability. The site test must authenticate before admitting clients.
    if ports:
        container["readinessProbe"] = {"tcpSocket": {"port": port}, "periodSeconds": 10}
    yield obj("Deployment", name, ns, "apps/v1", spec={
        "replicas": 1, "strategy": {"type": "Recreate"}, "selector": {"matchLabels": {LABEL: role}},
        "template": {
            "metadata": {"labels": {LABEL: role},
                         "annotations": {"actors.litek8s.dev/config": hashlib.sha256(settings.encode()).hexdigest()}},
            "spec": {
                "serviceAccountName": account, "automountServiceAccountToken": False, "enableServiceLinks": False,
                "securityContext": {"runAsNonRoot": True, "runAsUser": 65532, "runAsGroup": 65532,
                                    "fsGroup": 65532, "seccompProfile": {"type": "RuntimeDefault"}},
                "volumes": volumes, "containers": [container],
            },
        },
    })


def policy(role, ns, ingress):
    return obj("NetworkPolicy", "actors-" + role, ns, "networking.k8s.io/v1", spec={
        "podSelector": {"matchLabels": {LABEL: role}},
        "policyTypes": ["Ingress", "Egress"], "ingress": ingress, "egress": [],
    })


def source(namespace_name, *roles):
    return {"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": namespace_name}},
            "podSelector": {"matchExpressions": [{"key": LABEL, "operator": "In", "values": list(roles)}]}}


def ingress(port, peer):
    return {"from": [peer], "ports": [{"port": port, "protocol": "TCP"}]}


def egress(port, peer):
    return {"to": [peer], "ports": [{"port": port, "protocol": "TCP"}]}


def dns_egress():
    return {"to": [{"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "kube-system"}},
                    "podSelector": {"matchLabels": {"k8s-app": "kube-dns"}}}],
            "ports": [{"port": 53, "protocol": p} for p in ("UDP", "TCP")]}


def bridge_peer(site):
    return {"ipBlock": {"cidr": site["placement"]["bridge"].split(":")[0] + "/32"}}


def review(site):
    selection = site["review"]
    require(isinstance(selection, dict) and set(selection) - {"repository"} ==
            {"requester", "owner", "image", "harness", "tools", "snapshot", "modelAddress"},
            "invalid review profile")
    require(selection["image"] == site["placement"]["image"]
            and selection["harness"] in ("rig@1", "pi@1", "goose-managed@1")
            and all(isinstance(selection[k], str) and re.fullmatch(r"user/[A-Za-z0-9._-]{1,128}", selection[k])
                    for k in ("requester", "owner")), "invalid adapter or subject")
    tools = selection["tools"]
    require(isinstance(tools, list) and all(t in ("read_file", "propose_patch", "request_test", "load_skill") for t in tools)
            and len(set(tools)) == len(tools)
            and ("request_test" not in tools or "propose_patch" in tools), "invalid review tools")
    snapshot = selection["snapshot"]
    require(isinstance(snapshot, dict) and set(snapshot) - {"skills"} == {"files", "editable"}
            and isinstance(snapshot["files"], dict) and snapshot["editable"] != "docs/reference.txt"
            and (len(snapshot["files"]) == 2
                 or (len(snapshot["files"]) == 3 and "docs/reference.txt" in snapshot["files"]))
            and snapshot["editable"] in snapshot["files"], "invalid snapshot")
    skills = snapshot.get("skills", {})
    require(isinstance(skills, dict) and len(skills) <= 8
            and bool(skills) == ("load_skill" in tools), "invalid skill catalog")
    for name, content in skills.items():
        require(re.fullmatch(r"[a-z][a-z0-9-]{0,47}", name) and isinstance(content, str) and content.strip()
                and not re.search(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]", content)
                and len(json.dumps(content, ensure_ascii=False).encode()) <= 2048, "invalid skill")
    for name, content in snapshot["files"].items():
        require(len(name) <= 256 and all(re.fullmatch(r"[A-Za-z0-9_.-]+", part) and part not in (".", "..", ".git")
                                        for part in name.split("/"))
                and isinstance(content, str) and "\0" not in content
                and len(json.dumps(content, ensure_ascii=False).encode()) <= 4096, "invalid snapshot file")
    if "repository" in selection:
        repository = selection["repository"]
        project = dict(snapshot["files"])
        if len(project) == 3:
            project.pop("docs/reference.txt")
        pin = hashlib.sha256(json.dumps({"editable": snapshot["editable"], "files": project}, sort_keys=True,
                                        separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
        require(repository == {"id": "example/stock", "base": "fcf76b04b589ef68a1c7da90818fbea99933a599",
                               "snapshotDigest": "sha256:" + pin}
                and pin == "9cf119f62ff023485affa951a37e6f40e31329a7c28d48f54f7da91b775fae79",
                "unexpected stock snapshot or Git base")
    address = selection["modelAddress"]
    require(isinstance(address, str) and re.fullmatch(r"[0-9.]+:[1-9][0-9]{3,4}", address),
            "private IPv4 model endpoint required")
    ip, port = address.split(":")
    require(any(ipaddress.IPv4Address(ip) in ipaddress.ip_network(block)
                for block in ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"])
            and 1024 <= int(port) <= 65535 and int(port) not in (1053, 6443, 9443, 19444)
            and not 30000 <= int(port) <= 32767 and address != site["placement"]["bridge"], "invalid model route")
    config = dict(selection)
    config["model"] = endpoint(config.pop("modelAddress"), "model")
    return config, egress(int(port), {"ipBlock": {"cidr": ip + "/32"}})


def management(site, internal):
    yield namespace(SYSTEM)
    config = {"tlsConfig": TLS + "/server.json", "tenant": site["tenant"],
              "database": DATA + "/journal.db", "profile": "management"}
    peers = [ingress(8443, {"namespaceSelector": {"matchLabels": {"actors.litek8s.dev/client": "true"}}})]
    if "oversight" in site:
        selection = site["oversight"]
        config.update(auditKey=selection["auditKey"], oversight={
            "route": "critical-on-call", "supervisors": [{
                "id": "service/watch", "owner": selection["owner"],
                "revision": site["image"].split("@")[1], "permissions": selection["permissions"]}]})
        if internal:
            peers.append(ingress(8443, source(SYSTEM, "supervise")))
    if internal:
        config.update(profile="trusted-http", placement=site["placement"],
                      verifierKeys=TLS + "/verifier-jwks.json", evidence="/etc/host-evidence/proofs.json",
                      execution={
                          "tlsConfig": TLS + "/bridge.json", "clusterKeys": TLS + "/cluster-jwks.json",
                          "executionMcp": site.get("executionMcp", False), "generation": site["writerGeneration"],
                          "inventory": endpoint(INVENTORY, "inventory"),
                          "reconciliation": endpoint(INVENTORY, "reconciliation"),
                      })
        if config["execution"]["executionMcp"]:
            config["execution"].update(continuationKey=TLS + "/mcp-continuation.pem", continuationKeyId="mcp-1")
        yield service("coordinator", SYSTEM, "actors-internal", 9443)
        yield service("coordinator", SYSTEM, "actors-gateway", 19444)
        peers.extend([ingress(9443, bridge_peer(site)), ingress(19444, source(SYSTEM, "agentgateway"))])
    net = policy("coordinator", SYSTEM, peers)
    if internal:
        # The bundled server maps kubernetes.default.svc to the node bridge.
        # Allow the API service address and the translated TLS endpoint.
        net["spec"]["egress"] = [
            dns_egress(), egress(8443, source(STOCK, "inventory")),
            egress(443, {"ipBlock": {"cidr": "10.43.0.1/32"}}), egress(6443, bridge_peer(site)),
        ]
        if "review" in site:
            config["execution"]["review"], route = review(site)
            net["spec"]["egress"].append(route)
    yield net
    yield service("coordinator", SYSTEM, "actors", 8443)
    yield from application(site, "coordinator", config, persistent=True, internal=internal)


def inventory(site):
    yield namespace(STOCK)
    yield policy("inventory", STOCK, [ingress(8443, source(SYSTEM, "coordinator"))])
    yield service("inventory", STOCK, "inventory", 8443)
    yield from application(site, "inventory", {
        "tlsConfig": TLS + "/server.json", "database": DATA + "/inventory.db",
        "tenant": site["tenant"], "connector": "service/connector", "reconciler": "service/reconciliation",
        "generation": site["writerGeneration"],
    }, STOCK, persistent=True)


def permissions():
    runner = [{"kind": "ServiceAccount", "name": RUNNER, "namespace": SYSTEM}]
    name = RUNNER
    yield obj("Role", name, JOBS, RBAC, rules=[
        {"apiGroups": ["batch"], "resources": ["jobs"], "verbs": ["get", "create", "list", "watch", "patch", "delete"]},
        {"apiGroups": [""], "resources": ["serviceaccounts"], "verbs": ["get", "create", "delete"]},
    ])
    yield obj("RoleBinding", name, JOBS, RBAC, subjects=runner,
              roleRef={"apiGroup": RBAC.split("/")[0], "kind": "Role", "name": name})
    uid_reader = "actors-enrolled-namespaces"
    yield obj("ClusterRole", uid_reader, version=RBAC, rules=[{
        "apiGroups": [""], "resources": ["namespaces"], "verbs": ["get"], "resourceNames": ["kube-system", JOBS],
    }])
    yield obj("ClusterRoleBinding", uid_reader, version=RBAC, subjects=runner,
              roleRef={"apiGroup": RBAC.split("/")[0], "kind": "ClusterRole", "name": uid_reader})


def endpoint(host, prefix):
    return {"url": "https://" + host, "ca": TLS + "/" + prefix + "-ca.pem",
            "identity": TLS + "/" + prefix + "-client.pem"}


def execution(site):
    yield from management(site, True)
    yield from permissions()
    yield service("agentgateway", SYSTEM, "agentgateway", 9443)
    net = policy("agentgateway", SYSTEM, [ingress(9443, bridge_peer(site))])
    net["spec"]["egress"] = [dns_egress(), egress(19444, source(SYSTEM, "coordinator"))]
    yield net
    yield from application(site, "agentgateway", gateway_config.pod_listener(site, TLS))


def bootstrap(site):
    n = namespace(JOBS)
    n["metadata"]["annotations"] = {"litek8s.dev/trusted-agent-image": site["placement"]["image"],
                                    "litek8s.dev/trusted-agent-route": site["placement"]["route"],
                                    "litek8s.dev/trusted-agent-gateway": "agentgateway"}
    yield n
    yield obj("ResourceQuota", "actor-capacity", JOBS, spec={"hard": {
        "count/jobs.batch": "64", "count/serviceaccounts": "65", "pods": "128",
        "limits.cpu": "8", "limits.memory": "4Gi", "limits.ephemeral-storage": "2Gi",
    }})


def supervision(selection):
    require(isinstance(selection, dict) and set(selection) in (
        {"auditKey", "owner", "permissions"}, {"auditKey", "owner", "permissions", "watch"}),
        "unexpected supervision settings")
    permissions = selection["permissions"]
    require(re.fullmatch("user/[A-Za-z0-9_-]{1,128}", selection["owner"])
            and re.fullmatch("[a-f0-9]{64}", selection["auditKey"]) and selection["auditKey"] != "0" * 64
            and isinstance(permissions, list) and len(permissions) == len(set(permissions))
            and "report" in permissions and set(permissions) <= {"report", "notify", "pause", "cancel"},
            "invalid supervisor registration")
    if "watch" not in selection:
        return
    w = selection["watch"]
    require(isinstance(w, dict) and set(w) == {
        "assignment", "revision", "run", "generation", "cancelOnFinding", "maxPolls"}
        and re.fullmatch("[a-f0-9]{64}", w["assignment"]) and re.fullmatch("[A-Za-z0-9_-]{1,128}", w["run"])
        and all(type(w[f]) is int and 0 < w[f] < 2**53 for f in ("revision", "generation", "maxPolls"))
        and w["maxPolls"] <= 86400 and type(w["cancelOnFinding"]) is bool
        and (not w["cancelOnFinding"] or {"pause", "cancel"} <= set(permissions)), "invalid run selection")


def supervisor(site):
    watch = site["oversight"]["watch"]
    config = dict(watch, coordinator=endpoint("actors.actors-system.svc:8443", "coordinator"))
    net = policy("supervise", SYSTEM, [])
    net["spec"]["egress"] = [egress(8443, source(SYSTEM, "coordinator")), dns_egress()]
    yield net
    for resource in application(site, "supervise", config):
        if resource["kind"] != "Deployment":
            yield resource
            continue
        template = resource["spec"]["template"]
        template["spec"]["restartPolicy"] = "Never"
        yield obj("Job", "actors-supervise", SYSTEM, "batch/v1", spec={
            "template": template, "backoffLimit": 0, "activeDeadlineSeconds": min(86400, 30 + watch["maxPolls"] * 5),
            "ttlSecondsAfterFinished": 300,
        })


def render(site, profile):
    require(type(site) is dict and not set(site) - {
        "tenant", "image", "gatewayImage", "encryptedStorageClass", "writerGeneration", "placement", "existingBridge",
        "oversight", "executionMcp", "review"
    }, "unknown site settings")
    require(site["tenant"] == "shop-8", "only the shop-8 trial catalog is installed")
    pinned(site["image"])
    require(type(site.get("executionMcp", False)) is bool, "invalid MCP selection")
    if "oversight" in site:
        supervision(site["oversight"])
    if profile == "supervisor":
        require("watch" in site.get("oversight", {}), "approved supervision assignment required")
        return {"apiVersion": "v1", "kind": "List", "items": list(supervisor(site))}
    require(re.fullmatch(r"[a-z0-9][-a-z0-9.]*", site["encryptedStorageClass"]), "expected encrypted storage class")
    if profile in ("inventory", "trusted-http"):
        require(type(site["writerGeneration"]) is int and site["writerGeneration"] > 0, "invalid writer generation")
    if profile in ("bootstrap", "trusted-http", "bridge"):
        p = site["placement"]
        pinned(p["image"])
        require(p["namespace"] == JOBS and re.fullmatch(r"[A-Za-z0-9._-]{1,128}", p["route"]), "invalid job enrollment")
        require(not set(p) - {"clusterUid", "namespace", "namespaceUid", "image", "route", "node", "bridge"},
                "unknown placement property")
        ip, port = p["bridge"].split(":")
        require(any(ipaddress.IPv4Address(ip) in ipaddress.ip_network(block)
                    for block in ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"])
                and 1024 <= int(port) < 65536 and int(port) != 1053 and not 30000 <= int(port) <= 32767,
                "invalid shared bridge")
        bridge = {"listen": p["bridge"], "agentGatewayRoute": p["route"],
                  "agentGatewayService": gateway_config.SERVICE, "routes": {}}
        existing = site.get("existingBridge")
        require(existing is None or existing == bridge, "conflicting bridge route")
        if profile == "bridge":
            return {"startupConfig": bridge, "operatorRestartRequired": existing is None,
                    "requiredGateway": {"tls": True, "audience": gateway_config.AUDIENCE,
                                        "path": gateway_config.PATH, "method": "POST",
                                        "backend": "https://" + gateway_config.BACKEND,
                                        "backendIdentity": "service/agentgateway", "dispatchEnabled": False}}
        if profile == "trusted-http":
            pinned(site.get("gatewayImage", ""))
            require(existing == bridge, "shared route must already be configured and verified")
            require(all(re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", p[k]) and not p[k].startswith("replace-")
                        for k in ["node", "namespaceUid", "clusterUid"]),
                    "missing enrollment")
    parts = {"management": lambda: management(site, False), "inventory": lambda: inventory(site),
             "bootstrap": lambda: bootstrap(site), "trusted-http": lambda: execution(site)}
    return {"apiVersion": "v1", "kind": "List", "items": list(parts[profile]())}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=["management", "bootstrap", "bridge", "inventory", "trusted-http", "supervisor"])
    parser.add_argument("site", type=Path)
    args = parser.parse_args()
    try:
        result = render(json.loads(args.site.read_text(), object_pairs_hook=unique), args.profile)
    except (OSError, KeyError, ValueError, TypeError) as exc:
        sys.exit("refusing deployment: " + str(exc))
    print(json.dumps(result, indent=2))
