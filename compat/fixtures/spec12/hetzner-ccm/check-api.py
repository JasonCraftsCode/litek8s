#!/usr/bin/env python3
"""Replay stock Kubernetes v1.33.13 CCM requests on a disposable loopback API."""

import argparse
import json
import ssl
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen


FINALIZER = "service.kubernetes.io/load-balancer-cleanup"
UNINITIALIZED = "node.cloudprovider.kubernetes.io/uninitialized"
OPERATOR_FINALIZER = "fixture.example/other"
STRATEGIC = "application/strategic-merge-patch+json"


class Api:
    def __init__(self, base, ca, token_file):
        url = urlsplit(base)
        if url.hostname != "127.0.0.1" or url.port is None or url.path or url.query or url.fragment or url.username:
            raise ValueError("use a disposable API at http(s)://127.0.0.1:<port>")
        self.base = base
        self.ssl_context = ssl.create_default_context(cafile=ca) if url.scheme == "https" else None
        self.token = Path(token_file).read_text().strip() if token_file else None

    def request(self, method, path, expected, body=None, content_type="application/json"):
        headers = {"Accept": "application/json", "Content-Type": content_type}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        req = Request(self.base + path, json.dumps(body).encode() if body is not None else None,
                      headers, method=method)
        try:
            response = urlopen(req, context=self.ssl_context, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            result = json.load(response)
            codes = (expected,) if isinstance(expected, int) else expected
            assert response.code in codes, f"{method} {path}: expected {codes}, got {response.code}: {result}"
            return result

    def patch(self, path, body, expected=200):
        return self.request("PATCH", path, expected, body, STRATEGIC)


def node_initialization(api):
    path = "/api/v1/nodes/piece12-provider"
    api.request("POST", "/api/v1/nodes", 201, {
        "apiVersion": "v1", "kind": "Node", "metadata": {"name": "piece12-provider"},
        "spec": {"podCIDR": "10.42.11.0/24", "podCIDRs": ["10.42.11.0/24"],
                 "taints": [{"key": UNINITIALIZED, "value": "true", "effect": "NoSchedule"}]},
    })
    now = datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")
    api.patch(path + "/status", {"status": {
        "addresses": [{"type": "InternalIP", "address": "192.0.2.1"}],
        "conditions": [{"type": "Ready", "status": "True", "lastHeartbeatTime": now, "lastTransitionTime": now}],
    }})
    # CloudNodeController.syncNode updates the Node, then patches its addresses.
    for _ in range(5):
        node = api.request("GET", path, 200)
        node["spec"]["providerID"] = "hcloud://42"
        node["spec"]["taints"] = [t for t in node["spec"].get("taints", []) if t["key"] != UNINITIALIZED]
        node["metadata"]["labels"] = {"node.kubernetes.io/instance-type": "mock",
                                        "topology.kubernetes.io/zone": "mock-zone"}
        result = api.request("PUT", path, (200, 409), node)
        if result["kind"] == "Node":
            break
    else:
        raise AssertionError(f"CCM Node update kept conflicting: {result}")
    addresses = [{"type": "InternalIP", "address": "192.0.2.2"},
                 {"type": "InternalIP", "address": "2001:db8::2"},
                 {"type": "ExternalIP", "address": "198.51.100.2"}]
    api.patch(path + "/status", {"status": {"addresses": addresses + [{"$patch": "replace"}]}})
    api.patch(path + "/status", {"status": {"conditions": [
        {"type": "NetworkUnavailable", "status": "False", "reason": "RouteCreated"}
    ]}})
    live = api.request("GET", path, 200)
    assert live["status"]["addresses"] == addresses, live["status"]["addresses"]
    assert {c["type"]: c["status"] for c in live["status"]["conditions"]} == {
        "Ready": "True", "NetworkUnavailable": "False"
    }, live["status"]
    assert live["spec"]["providerID"] == "hcloud://42", live["spec"]
    assert live["spec"]["podCIDR"] == "10.42.11.0/24", live["spec"]
    assert not any(t["key"] == UNINITIALIZED for t in live["spec"].get("taints", [])), live["spec"]


def load_balancer_cleanup(api):
    base = "/api/v1/namespaces/default/services"
    path = base + "/piece12-lb"
    status = path + "/status"
    created = api.request("POST", base, 201, {
        "apiVersion": "v1", "kind": "Service",
        "metadata": {"name": "piece12-lb", "finalizers": [OPERATOR_FINALIZER]},
        "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Cluster", "ports": [{"port": 80}]},
    })
    spec = created["spec"]
    assert spec["ports"][0]["nodePort"] > 0, spec
    # servicehelper.PatchService sends ObjectMeta changes to /status.
    live = api.patch(status, {"metadata": {"finalizers": [FINALIZER],
                                           "$setElementOrder/finalizers": [OPERATOR_FINALIZER, FINALIZER]}})
    assert set(live["metadata"]["finalizers"]) == {OPERATOR_FINALIZER, FINALIZER}, live["metadata"]
    ingress = [{"ip": "203.0.113.42", "ipMode": "VIP"}]
    live = api.patch(status, {"spec": {"type": "ClusterIP"},
                              "status": {"loadBalancer": {"ingress": ingress}}})
    assert live["spec"] == spec, live["spec"]
    assert live["status"]["loadBalancer"]["ingress"] == ingress, live["status"]
    api.request("DELETE", path, (200, 202))
    live = api.request("GET", path, 200)
    assert live["metadata"].get("deletionTimestamp"), live["metadata"]
    api.patch(status, {"metadata": {"finalizers": ["fixture.example/late"]}}, expected=422)
    # Simulate CCM recovery. Only its own finalizer is removed.
    remove_cloud = {"metadata": {"$deleteFromPrimitiveList/finalizers": [FINALIZER],
                                 "$setElementOrder/finalizers": [OPERATOR_FINALIZER]}}
    dry_run = api.patch(status + "?dryRun=All", remove_cloud)
    assert dry_run["metadata"]["finalizers"] == [OPERATOR_FINALIZER], dry_run["metadata"]
    assert FINALIZER in api.request("GET", path, 200)["metadata"]["finalizers"]
    live = api.patch(status, remove_cloud)
    assert live["metadata"]["finalizers"] == [OPERATOR_FINALIZER], live["metadata"]
    gone = api.patch(status, {"metadata": {"finalizers": None}})
    assert not gone["metadata"].get("finalizers"), gone["metadata"]
    api.request("GET", path, 404)
    api.request("POST", base, 201, {"apiVersion": "v1", "kind": "Service",
                                   "metadata": {"name": "piece12-reuse"}, "spec": spec})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("--ca")
    parser.add_argument("--token-file")
    args = parser.parse_args()
    api = Api(args.base, args.ca, args.token_file)
    print(api.request("GET", "/version", 200)["gitVersion"], flush=True)
    failed = False
    for scenario in (node_initialization, load_balancer_cleanup):
        try:
            scenario(api)
            print(f"PASS {scenario.__name__}")
        except AssertionError as error:
            print(f"FAIL {scenario.__name__}: {error}")
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
