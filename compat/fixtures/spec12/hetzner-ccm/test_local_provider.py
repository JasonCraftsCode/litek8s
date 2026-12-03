"""Run with python3 -m unittest discover -s compat/fixtures/spec12/hetzner-ccm."""

import http.client
import json
import threading
import unittest
from urllib.parse import urlencode

from local_provider import INGRESS, LB_TYPE, LOCATION, Provider, SERVERS, TOKEN, UID_LABEL


class ProviderTest(unittest.TestCase):
    def setUp(self):
        self.server = Provider(port=0)
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.thread.join)
        self.addCleanup(self.server.shutdown)

    def request(self, method, path, status=200, body=None, token=TOKEN):
        conn = http.client.HTTPConnection(*self.server.server_address, timeout=5)
        try:
            conn.request(method, path, json.dumps(body) if body is not None else None,
                         {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
            response = conn.getresponse()
            data = response.read()
            self.assertEqual(response.status, status, data)
            return json.loads(data) if data else None
        finally:
            conn.close()

    def test_loopback_endpoint_rejects_wrong_token_and_proxy_requests(self):
        self.assertEqual(self.server.server_address[0], "127.0.0.1")
        self.request("GET", "/v1/locations", status=401, token="wrong")
        self.request("GET", "http://provider.example/v1/locations", status=400)
        self.request("CONNECT", "provider.example:443", status=400)
        self.assertEqual(self.request("GET", "/v1/locations")["locations"], [LOCATION])

    def test_server_lookup_by_name_and_id(self):
        for server_id, server in SERVERS.items():
            with self.subTest(server=server["name"]):
                by_name = self.request("GET", f"/v1/servers?name={server['name']}")
                by_id = self.request("GET", f"/v1/servers/{server_id}")
                self.assertEqual(by_name["servers"], [server])
                self.assertEqual(by_id["server"], server)
        self.assertEqual(self.request("GET", "/v1/servers?name=absent")["servers"], [])
        self.request("GET", "/v1/servers/99", status=404)

    def test_load_balancer_requests_and_delete_outage(self):
        balancers = "/v1/load_balancers"
        by_uid = balancers + "?" + urlencode({"label_selector": f"{UID_LABEL}=fixture-a"})
        self.assertEqual(self.request("GET", by_uid)["load_balancers"], [])
        self.assertEqual(self.request("GET", "/v1/load_balancer_types")["load_balancer_types"], [LB_TYPE])
        created = self.request("POST", balancers, status=201, body={
            "name": "fixture-lb", "load_balancer_type": LB_TYPE["id"], "location": LOCATION["name"],
            "labels": {UID_LABEL: "fixture-a"},
        })
        lb = created["load_balancer"]
        path = f"{balancers}/{lb['id']}"
        self.assertEqual(lb["public_net"]["ipv4"]["ip"], INGRESS)
        self.assertEqual(self.request("GET", balancers + "?name=fixture-lb")["load_balancers"], [lb])
        self.assertEqual(self.request("GET", by_uid)["load_balancers"], [lb])
        action = created["action"]
        self.assertEqual(self.request("GET", f"/v1/actions?id={action['id']}")["actions"], [action])

        target = {"type": "server", "server": {"id": 42}, "use_private_ip": False}
        self.request("POST", path + "/actions/add_target", status=201, body=target)
        self.request("POST", path + "/actions/add_service", status=201, body={
            "protocol": "tcp", "listen_port": 80, "destination_port": 30080,
        })
        self.request("POST", path + "/actions/update_service", status=201, body={
            "protocol": "tcp", "listen_port": 80, "destination_port": 30081,
        })
        lb = self.request("GET", path)["load_balancer"]
        self.assertEqual(lb["targets"], [target])
        self.assertEqual([svc["destination_port"] for svc in lb["services"]], [30081])

        self.request("POST", "/fixture/delete-outage", body={"enabled": True})
        self.request("DELETE", path, status=503)
        self.assertEqual(self.request("GET", by_uid)["load_balancers"], [lb])
        self.assertEqual(self.request("GET", "/fixture/state")["attempts"]["delete_unavailable"], 1)

        self.request("POST", "/fixture/delete-outage", body={"enabled": False})
        self.request("DELETE", path, status=204)
        self.assertEqual(self.request("GET", by_uid)["load_balancers"], [])
        self.request("GET", path, status=404)
