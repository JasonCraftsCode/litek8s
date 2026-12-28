#!/usr/bin/env python3
"""Private A2A status delivery through a real mTLS coordinator and receiver."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
from queue import Empty, Queue
import ssl
import sys
import tempfile
from threading import Thread

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lifecycle import PROPOSAL, coordinator, enroll
from management import TENANT, Trial, require

PATH = "/v1alpha1/a2a/notifications"
CREATE = "CreateTaskPushNotificationConfig"
GET = "GetTaskPushNotificationConfig"
LIST = "ListTaskPushNotificationConfigs"
DELETE = "DeleteTaskPushNotificationConfig"


@contextmanager
def receiver(t):
    t.certificate("notifier", 43, "clientAuth")
    leaf = t.openssl("x509", "-in", "notifier.pem", "-outform", "DER")
    (t.root / "notify.pem").write_bytes((t.root / "notifier.pem").read_bytes()
                                       + (t.root / "notifier.key").read_bytes())
    incoming = Queue()

    class Handler(BaseHTTPRequestHandler):
        step = 0

        def log_message(self, *args):
            pass

        def do_POST(self):
            require(self.connection.getpeercert(binary_form=True) == leaf, "incorrect notifier identity")
            require(self.headers["Content-Type"] == "application/a2a+json"
                    and self.headers["A2A-Version"] == "1.0", "wrong A2A version")
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            Handler.step += 1
            self.send_response(307 if Handler.step == 1 else 204)
            if Handler.step == 1:
                self.send_header("Location", origin + "/unexpected")
            self.end_headers()
            incoming.put((self.path, body))

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(t.root / "server.pem", t.root / "server.key")
    ctx.load_verify_locations(cafile=str(t.root / "ca.pem"))
    ctx.verify_mode = ssl.CERT_REQUIRED
    with HTTPServer(("127.0.0.1", 0), Handler) as listener:
        listener.socket = ctx.wrap_socket(listener.socket, server_side=True)
        origin = f"https://127.0.0.1:{listener.server_port}"
        thread = Thread(target=listener.serve_forever, daemon=True)
        thread.start()
        try:
            yield origin, incoming
        finally:
            listener.shutdown()
            thread.join(2)
            require(not thread.is_alive(), "notification receiver still active")


def trial(t, origin, incoming):
    endpoint = {"url": origin, "ca": "ca.pem", "identity": "notify.pem"}
    callback = {"tenant": TENANT, "subject": "user/ana", "destination": endpoint}
    t.transport["a2a"]["callback"] = callback
    t.configure()
    require(t.check(True)["transport"]["a2aNotifications"], "missing preflight capability")
    require(not list(t.root.glob("*.db*")), "preflight created storage")

    def rpc(method, params, *, ok=True):
        response = t.request("ana", "a2a", {"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        require(("result" in response) == ok and ("error" in response) != ok,
                f"unexpected outcome for {method}")
        return response.get("result")

    def receive(key, state):
        path, body = incoming.get(timeout=8)
        require(path == PATH, "followed a redirect")
        event = body["statusUpdate"]
        require(set(body) == {"statusUpdate"} and set(event) == {"taskId", "status", "metadata", "contextId"}
                and event["taskId"] == key and event["status"] == {"state": state}
                and set(event["metadata"]) == {"deliveryId"} and len(event["metadata"]["deliveryId"]) == 64,
                "unexpected fields in callback")
        return event

    def subscribe(key):
        params = {"taskId": key, "url": origin + PATH}
        for invalid in [dict(params, url=origin + "/other"), dict(params, token="fake"),
                        dict(params, tenant="another"), dict(params, url="http://127.0.0.1/"),
                        dict(params, authentication={"scheme": "Bearer"})]:
            rpc(CREATE, invalid, ok=False)
        config = rpc(CREATE, params)
        require(config == rpc(CREATE, params), "duplicate subscription")
        return config

    with coordinator(t):
        enroll(t)
        require(t.request("ana", "a2a/card")["capabilities"]["pushNotifications"], "missing capability")
        key = t.request("ana", "operations", PROPOSAL, 202)["operationId"]
        config = subscribe(key)
        query = {"taskId": key, "id": config["id"]}
        first = receive(key, "TASK_STATE_INPUT_REQUIRED")
        require(rpc(GET, query) == config, "stored configuration changed")
        rpc(GET, dict(query, id="another"), ok=False)
    # Delivery failed with a redirect. Changing the administrator's address
    # cannot relocate a previously registered callback after restart.
    endpoint["url"] = "https://127.0.0.1:1"
    t.configure()
    with coordinator(t):
        require(not rpc(LIST, {"taskId": key})["configs"], "callback moved with route")
    endpoint["url"] = origin
    t.configure()
    with coordinator(t):
        require(rpc(LIST, {"taskId": key})["configs"] == [config], "subscription lost on restart")
        require(first == receive(key, "TASK_STATE_INPUT_REQUIRED"), "delivery ID changed")
        rpc("CancelTask", {"id": key})
        end = receive(key, "TASK_STATE_CANCELED")
        require(first["metadata"] != end["metadata"], "different statuses share delivery ID")
        require(rpc(DELETE, query) == {}, "unsubscribe failed")
        rpc(GET, query, ok=False)
        key2 = t.request("ana", "operations", dict(PROPOSAL, requestKey="revoke-here"), 202)["operationId"]
        subscribe(key2)
        receive(key2, "TASK_STATE_INPUT_REQUIRED")
        revision = t.request("mira", "integrations")["ownershipRevision"]
        t.request("mira", "actors/support/changes", {"change": "revoke", "revision": revision})
        t.request("ana", "a2a/card", expected=403)
        try:
            incoming.get(timeout=4)
        except Empty:
            return {"redirectFollowed": False, "restart": True, "uniqueUpdates": 3, "afterRevocation": 0}
        raise RuntimeError("notification after revocation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        t = Trial(args.binary.resolve(strict=True), Path(directory))
        with receiver(t) as (origin, incoming):
            print(json.dumps(trial(t, origin, incoming), sort_keys=True))
