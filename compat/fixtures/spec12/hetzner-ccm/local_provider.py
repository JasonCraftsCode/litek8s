#!/usr/bin/env python3
"""Loopback Hetzner API test double for the pinned Spec 12 CCM."""

import json
import re
from collections import Counter
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

PORT = 18442
ORIGIN = f"http://127.0.0.1:{PORT}"
TOKEN = "spec12-local-synthetic"
UID_LABEL = "hcloud-ccm/service-uid"
INSTANCE = "cx23"
INGRESS = "203.0.113.42"
LOCATION = {"id": 1, "name": "fsn1", "network_zone": "eu-central"}
LB_TYPE = {"id": 1, "name": "lb11", "max_targets": 5, "max_services": 5}
NODES = {f"lk{i}": (40 + i, f"192.168.77.{80 + i}") for i in (1, 2, 3)}
SERVERS = {
    server_id: {
        "id": server_id, "name": name, "status": "running",
        "public_net": {"ipv4": {"ip": ip}},
        "server_type": {"id": 1, "name": INSTANCE}, "location": LOCATION,
    }
    for name, (server_id, ip) in NODES.items()
}


class Provider(HTTPServer):
    def __init__(self, port=PORT):
        super().__init__(("127.0.0.1", port), Handler)
        self.balancers = {}
        self.actions = {}
        self.block_delete = False
        self.attempts = Counter()
        self.sequence = 100

    def action(self, command, lb_id):
        action_id = len(self.actions) + 1
        action = {
            "id": action_id, "command": command, "status": "success", "progress": 100,
            "resources": [{"id": lb_id, "type": "load_balancer"}],
            "started": "2025-01-01T00:00:00Z", "finished": "2025-01-01T00:00:00Z",
        }
        self.actions[action_id] = action
        return action


class ApiError(Exception):
    def __init__(self, status, code, message):
        self.status = status
        self.body = {"error": {"code": code, "message": message}}


def listing(key, items):
    items = list(items)
    return {key: items, "meta": {"pagination": {
        "page": 1, "per_page": 50, "last_page": 1, "total_entries": len(items),
    }}}


class Handler(BaseHTTPRequestHandler):
    def handle_request(self):
        try:
            parsed = urlsplit(self.path)
            # The CCM also points its HTTP(S) proxies here. Never forward requests.
            if not self.path.startswith("/") or parsed.netloc or parsed.scheme:
                raise ApiError(400, "invalid_input", "fixture accepts origin-form requests only")
            if self.headers.get("Authorization") != f"Bearer {TOKEN}":
                raise ApiError(401, "unauthorized", "expected fixture credential")
            query = parse_qs(parsed.query)
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"]))) if (
                self.headers.get("Content-Length")
            ) else {}
            status, result = self.dispatch(parsed.path, query, body)
        except ApiError as error:
            status, result = error.status, error.body
        except (ValueError, KeyError, TypeError) as error:
            status, result = 400, {"error": {"code": "invalid_input", "message": str(error)}}
        data = json.dumps(result).encode() if result is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_DELETE = do_CONNECT = handle_request

    def dispatch(self, path, query, body):
        provider = self.server
        method = self.command
        if method == "GET":
            if path == "/fixture/state":
                return 200, {"balancers": list(provider.balancers.values()),
                             "attempts": dict(provider.attempts), "block_delete": provider.block_delete}
            if path == "/v1/locations":
                return 200, listing("locations", [LOCATION])
            if path == "/v1/servers":
                name = query.get("name", [None])[0]
                return 200, listing("servers", (s for s in SERVERS.values() if name in (None, s["name"])))
            server = re.fullmatch(r"/v1/servers/(\d+)", path)
            if server and int(server[1]) in SERVERS:
                return 200, {"server": SERVERS[int(server[1])]}
            if path == "/v1/load_balancer_types":
                return 200, listing("load_balancer_types", [LB_TYPE])
            if path == "/v1/load_balancers":
                balancers = list(provider.balancers.values())
                if "name" in query:
                    balancers = [lb for lb in balancers if lb["name"] == query["name"][0]]
                if "label_selector" in query:
                    key, value = query["label_selector"][0].split("=", 1)
                    balancers = [lb for lb in balancers if lb["labels"].get(key) == value]
                return 200, listing("load_balancers", balancers)
            if path == "/v1/actions":
                ids = query.get("id", [])
                return 200, listing("actions", (a for key, a in provider.actions.items()
                                                if not ids or str(key) in ids))
            action = re.fullmatch(r"/v1/actions/(\d+)", path)
            if action and int(action[1]) in provider.actions:
                return 200, {"action": provider.actions[int(action[1])]}

        if method == "POST" and path == "/fixture/delete-outage":
            provider.block_delete = body["enabled"] is True
            return 200, {"block_delete": provider.block_delete}
        if method == "POST" and path == "/v1/load_balancers":
            return self.create_balancer(body)

        lb_path = re.fullmatch(r"/v1/load_balancers/(\d+)(?:/actions/([a-z_]+))?", path)
        if lb_path and (lb_id := int(lb_path[1])) in provider.balancers:
            lb = provider.balancers[lb_id]
            if method == "GET" and not lb_path[2]:
                return 200, {"load_balancer": lb}
            if method == "DELETE" and not lb_path[2]:
                if provider.block_delete:
                    provider.attempts["delete_unavailable"] += 1
                    raise ApiError(503, "service_error", "fixture Load Balancer deletion outage")
                del provider.balancers[lb_id]
                provider.attempts["deleted"] += 1
                return 204, None
            if method == "POST" and lb_path[2] in ("add_target", "remove_target", "add_service",
                                                     "update_service", "delete_service"):
                command = lb_path[2]
                self.change_balancer(lb, command, body)
                provider.attempts[command] += 1
                return 201, {"action": provider.action(command, lb_id)}
        raise ApiError(404, "not_found", f"unmodeled fixture request: {method} {path}")

    def create_balancer(self, body):
        provider = self.server
        if (body["load_balancer_type"] not in (LB_TYPE["id"], LB_TYPE["name"])
                or body["location"] != LOCATION["name"]):
            raise ApiError(400, "invalid_input", "expected fixture type and location")
        if not body["labels"][UID_LABEL]:
            raise ApiError(400, "invalid_input", "expected Service UID")
        if any(lb["name"] == body["name"] for lb in provider.balancers.values()):
            raise ApiError(409, "uniqueness_error", "Load Balancer name already exists")
        provider.sequence += 1
        lb_id = provider.sequence
        lb = {
            "id": lb_id, "name": body["name"], "labels": body["labels"],
            "public_net": {"enabled": True, "ipv4": {"ip": INGRESS}},
            "location": LOCATION, "load_balancer_type": LB_TYPE,
            "algorithm": body.get("algorithm", {"type": "round_robin"}),
            "services": [], "targets": [], "private_net": [],
        }
        provider.balancers[lb_id] = lb
        provider.attempts["created"] += 1
        return 201, {"load_balancer": lb, "action": provider.action("create_load_balancer", lb_id)}

    @staticmethod
    def change_balancer(lb, command, body):
        if command.endswith("_target"):
            server_id = body["server"]["id"]
            if body["type"] != "server" or server_id not in SERVERS or body.get("use_private_ip"):
                raise ApiError(400, "invalid_input", "expected a public fixture server target")
            targets = [target for target in lb["targets"] if target["server"]["id"] != server_id]
            if command == "add_target":
                targets.append(body)
            lb["targets"] = targets
        else:
            listen_port = body["listen_port"]
            services = [service for service in lb["services"] if service["listen_port"] != listen_port]
            if command != "delete_service":
                if body["protocol"] != "tcp" or not 30000 <= body["destination_port"] <= 32767:
                    raise ApiError(400, "invalid_input", "expected a TCP NodePort destination")
                services.append(body)
            lb["services"] = services


if __name__ == "__main__":
    with Provider() as server:
        print(f"Spec 12 fixture provider listening on {ORIGIN}", flush=True)
        server.serve_forever()
