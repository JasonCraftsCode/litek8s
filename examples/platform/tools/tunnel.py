"""Render a cloudflared ingress fragment from a trusted grant and Kubernetes lists."""
import argparse
import json
from pathlib import Path
import re
import tempfile


def dns(value):
    if not (isinstance(value, str) and len(value) <= 253 and all(
            re.fullmatch("[a-z0-9](?:[-a-z0-9]{0,61}[a-z0-9])?", label)
            for label in value.split("."))):
        raise ValueError("invalid DNS name")
    return value


def label(value):
    if "." in dns(value):
        raise ValueError("expected a single DNS label")
    return value


def origin(services, namespace, backend):
    if set(backend) != {"service"}:
        raise ValueError("only Service backends are supported")
    service = backend["service"]
    name = label(service["name"])
    spec = services[namespace, name]
    if (spec.get("type", "ClusterIP") != "ClusterIP" or not spec.get("selector")
            or not spec.get("clusterIP") or spec["clusterIP"] == "None" or spec.get("externalIPs")):
        raise ValueError("expected an internal, selector-backed ClusterIP")
    target = service["port"]
    ports = [p["port"] for p in spec["ports"] if
             target == {"number": p["port"]} or (p.get("name") and target == {"name": p["name"]})]
    if len(ports) != 1 or type(ports[0]) is not int or not 1 <= ports[0] <= 65535:
        raise ValueError("missing or ambiguous Service port")
    if any(p.get("protocol", "TCP") != "TCP" for p in spec["ports"] if p["port"] == ports[0]):
        raise ValueError("non-TCP or ambiguous port")
    return f"http://{name}.{namespace}.svc.cluster.local:{ports[0]}"


def render(grants, resources):
    services, owners, routes = {}, {}, {}
    for obj in resources:
        if obj["kind"] != "Service" or obj["apiVersion"] != "v1":
            continue
        meta = obj["metadata"]
        key = meta["namespace"], meta["name"]
        if key in services or meta.get("deletionTimestamp"):
            raise ValueError("ambiguous or terminating Service")
        services[key] = obj["spec"]
    for obj in resources:
        if obj["kind"] != "Ingress":
            continue
        spec, meta = obj["spec"], obj["metadata"]
        if spec.get("ingressClassName") != "litek8s-tunnel" or meta.get("deletionTimestamp"):
            continue
        ns = label(meta["namespace"])
        if (obj["apiVersion"] != "networking.k8s.io/v1" or set(spec) != {"rules", "ingressClassName"}
                or not spec["rules"] or meta.get("annotations", {}).keys() - {"kubectl.kubernetes.io/last-applied-configuration"}):
            raise ValueError("unsupported Ingress options")
        for rule in spec["rules"]:
            host = dns(rule["host"])
            if (grants.get(host) != {"namespace": ns, "ingressUid": meta["uid"]}
                    or not meta["uid"] or owners.setdefault(host, meta["uid"]) != meta["uid"]):
                raise ValueError("missing or conflicting host grant")
            if not rule["http"]["paths"]:
                raise ValueError("expected a path")
            for item in rule["http"]["paths"]:
                path, kind = item["path"], item["pathType"]
                if (not re.fullmatch(r"/[A-Za-z0-9_./-]*", path) or "//" in path
                        or set(path.split("/")) & {".", ".."} or kind not in ("Exact", "Prefix")):
                    raise ValueError("unsupported path")
                if kind == "Prefix":
                    path = path.rstrip("/") or "/"
                key = host, path, kind
                if key in routes:
                    raise ValueError("duplicate route")
                routes[key] = origin(services, ns, item["backend"])
    # First match wins. Kubernetes chooses the longest path and then Exact.
    rules = []
    for host, path, kind in sorted(routes, key=lambda k: (k[0], -len(k[1]), k[1], k[2])):
        pattern = "^" + path.replace(".", r"\.")
        pattern += "$" if kind == "Exact" else ("(/|$)" if path != "/" else "")
        rules.append({"hostname": host, "path": pattern, "service": routes[host, path, kind]})
    return {"ingress": rules + [{"service": "http_status:404"}]}


def publish(target, grants, resources):
    data = json.dumps(render(grants, resources), indent=2) + "\n"
    if target.exists() and target.read_text() == data:
        return
    with tempfile.TemporaryDirectory(dir=target.parent) as stage:
        candidate = Path(stage) / "routes.json"
        candidate.write_text(data)
        candidate.replace(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("grants", type=Path)
    parser.add_argument("resources", type=Path, help="complete Ingress and Service list in JSON")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    publish(args.output, json.loads(args.grants.read_text()), json.loads(args.resources.read_text())["items"])
