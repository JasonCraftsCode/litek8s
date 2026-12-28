#!/usr/bin/env python3
"""Standalone Agentgateway comparison behind the authenticated litek8s gateway.

Use a disposable host. Agentgateway opens a wildcard port with a fresh
random client key. The mock upstream and all control traffic use loopback.
"""

import argparse
import http.client
import http.server
import json
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import threading
import time


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="path to a verified Agentgateway 1.8.1 binary")
    binary = parser.parse_args().binary.resolve(strict=True)
    version = json.loads(subprocess.check_output([binary, "--version"]))
    require(version["version"] == "1.8.1", "this fixture requires Agentgateway 1.8.1")
    client_key = secrets.token_hex(32)
    backend_key = secrets.token_hex(32)
    observed = []

    class Mock(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            observed.append(self.headers.get_all("authorization"))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, *args):
            pass

    with tempfile.TemporaryDirectory() as directory, http.server.HTTPServer(("127.0.0.1", 0), Mock) as upstream:
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        config = Path(directory) / "agentgateway.yaml"
        route = {
            "name": "inventory",
            "matches": [{"path": {"exact": "/v1/stock"}, "method": "GET"}],
            "policies": {
                "apiKey": {"mode": "strict", "keys": [{"key": client_key}]},
                "localRateLimit": [{"maxTokens": 1, "tokensPerFill": 1, "fillInterval": "60s"}],
            },
            "backends": [{
                "host": f"127.0.0.1:{upstream.server_port}",
                "policies": {"backendAuth": {"key": {"value": backend_key}}},
            }],
        }
        config.write_text(json.dumps({
            "config": {"adminAddr": "off", "statsAddr": "off", "readinessAddr": "off", "workerThreads": 1},
            "binds": [{"port": port, "listeners": [{"protocol": "HTTP", "routes": [route]}]}],
        }))
        config.chmod(0o600)
        command = [binary, "-f", config]
        checked = subprocess.run([*command, "--validate-only"], cwd=directory, capture_output=True, timeout=15)
        require(checked.returncode == 0, "Agentgateway rejected the generated fixture")
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        with tempfile.TemporaryFile() as logs:
            process = subprocess.Popen(command, cwd=directory, stdout=logs, stderr=logs)
            try:
                def request(key, path="/v1/stock"):
                    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
                    try:
                        connection.request("GET", path, headers={"Authorization": f"Bearer {key}"})
                        response = connection.getresponse()
                        return response.status, response.read()
                    finally:
                        connection.close()

                deadline = time.monotonic() + 10
                while True:
                    require(process.poll() is None, "Agentgateway exited before readiness")
                    try:
                        status, _ = request("invalid", "/unknown")
                        require(status == 404, f"unexpected fallback status {status}")
                        break
                    except ConnectionRefusedError:
                        require(time.monotonic() < deadline, "Agentgateway did not start")
                        time.sleep(0.05)
                require(request(client_key) == (200, b"ok"), "authorized request failed")
                require(request("invalid")[0] in (401, 403), "a second identity was not denied")
                require(request(client_key)[0] == 429, "request limit did not reject excess traffic")
                require(observed == [[f"Bearer {backend_key}"]], "upstream identity or dispatch count mismatch")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                upstream.shutdown()
                thread.join()
            logs.seek(0)
            output = logs.read()
            require(client_key.encode() not in output and backend_key.encode() not in output, "credential in gateway logs")
        print(json.dumps({"gateway": version["version"], "revision": version["git_revision"],
                          "authorized": 1, "denied": 1, "throttled": 1, "upstream_requests": len(observed)}))


if __name__ == "__main__":
    main()
