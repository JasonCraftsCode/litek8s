from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch, Mock

from fleetdm import MAX_BODY, enrich, get_host, instant
from planner import plan


class Inventory(unittest.TestCase):
    def setUp(self):
        self.origin = "https://fleet.example.test"
        identity = "5a96ea7b-d742-4edb-91ff-6b1daf1c57ce"
        self.host = dict(id=7, uuid=identity, fleet_id=2, platform="ubuntu", os_name="Ubuntu", os_version="24.04",
                         status="online", cpu_type="arm64", seen_time="2020-12-26T12:00:01Z",
                         detail_updated_at="2020-12-25T11:00:01Z", users=["private"], membership="standalone")
        self.now = instant("2020-12-26T12:00:04Z")
        self.record = dict(machineId="host-7", nodeName="node7", revision=4, online=True, confirmedAt=self.now - 25,
                           membership=dict(clusterId="alpha", nodeUid="node7-3"),
                           fleet=dict(hostId=7, origin=self.origin, uuid=identity, fleetId=2))

    def read(self, **changes):
        with patch("fleetdm.get_host", return_value=dict(self.host, **changes)):
            return enrich(self.record, self.origin, "fixture", self.now)

    def test_project_only_host_facts_and_keep_membership_evidence(self):
        report = self.read()
        self.assertEqual(report["membership"], self.record["membership"])
        self.assertEqual(report["confirmedAt"], self.record["confirmedAt"])
        self.assertNotIn("private", json.dumps(report))
        self.assertEqual(report["hostFacts"]["os_name"], "Ubuntu")
        self.record["membership"] = "standalone"
        self.assertEqual(self.read()["membership"], "standalone")

    def test_binding_and_time_checks(self):
        for bad in (dict(id=2), dict(uuid="00000000-0000-0000-0000-000000000001"),
                    dict(fleet_id=1), dict(fleet_id=None), dict(seen_time="2020-12-26T12:01:00Z")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.read(**bad)
        with patch("fleetdm.get_host") as fetch, self.assertRaises(ValueError):
            enrich(self.record, "https://another.example.test", "fixture", self.now)
        fetch.assert_not_called()

    def test_offline_or_stale_blocks_cluster_calls(self):
        ask = Mock()
        for report in (self.read(status="offline"), self.read(seen_time="2020-12-26T11:00:00Z")):
            with self.assertRaisesRegex(ValueError, "stale or offline"):
                plan(report, "op", 1, "beta", self.now, 120, ask)
        ask.assert_not_called()

    def test_bounded_get_and_no_redirect(self):
        with patch("fleetdm.http.client.HTTPSConnection") as https:
            conn = https.return_value
            reply = conn.getresponse.return_value
            reply.status = 200
            reply.read.return_value = json.dumps({"host": self.host}).encode()
            self.assertEqual(get_host(self.origin, 7, "fixture"), self.host)
            conn.request.assert_called_once_with("GET", "/api/v1/fleet/hosts/7",
                                                headers={"Authorization": "Bearer fixture", "Accept": "application/json"})
            reply.read.return_value = b"x" * (MAX_BODY + 1)
            with self.assertRaisesRegex(ValueError, "oversized"):
                get_host(self.origin, 7, "fixture")
            reply.status = 302
            with self.assertRaisesRegex(ValueError, "302"):
                get_host(self.origin, 7, "fixture")
            self.assertEqual(conn.request.call_count, 3)
        for endpoint in ("http://host", "https://host/path", "https://a@b", "https://host?query"):
            with self.assertRaisesRegex(ValueError, "HTTPS origin"):
                get_host(endpoint, 7, "fixture")

    def test_cli_reads_one_host_over_verified_tls(self):
        calls = []
        data = json.dumps({"host": self.host}).encode()

        class API(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                calls.append((self.path, self.headers["Authorization"]))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(data)

        with tempfile.TemporaryDirectory() as temp, HTTPServer(("127.0.0.1", 0), API) as server:
            cert, key, record = (Path(temp) / f for f in ("ca.pem", "key.pem", "host.json"))
            subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                            "-subj", "/CN=trial", "-addext", "subjectAltName=IP:127.0.0.1",
                            "-keyout", key, "-out", cert], check=True, capture_output=True, timeout=15)
            ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.load_cert_chain(cert, key)
            server.socket = ctx.wrap_socket(server.socket, server_side=True)
            origin = f"https://127.0.0.1:{server.server_port}"
            self.record["fleet"]["origin"] = origin
            record.write_text(json.dumps(self.record))
            worker = threading.Thread(target=server.serve_forever, args=(.05,), daemon=True)
            worker.start()
            try:
                result = subprocess.run([sys.executable, Path(__file__).with_name("fleetdm.py").resolve(),
                                         record, "--origin", origin, "--ca", cert], input="fixture\n",
                                        capture_output=True, text=True, check=True, timeout=15, cwd=temp)
            finally:
                server.shutdown()
                worker.join()
        self.assertEqual(calls, [("/api/v1/fleet/hosts/7", "Bearer fixture")])
        self.assertNotIn("fixture", result.stdout + result.stderr)
        self.assertEqual(json.loads(result.stdout)["membership"], self.record["membership"])


if __name__ == "__main__":
    unittest.main()
