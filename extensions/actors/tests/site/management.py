#!/usr/bin/env python3
"""Start and interrupt a disposable management binary on loopback. No cluster."""
import argparse
import hashlib
import http.client
import json
import os
import socket
import ssl
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

ORIGIN = "https://client.example"
TENANT = "shop-8"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


class Trial:
    def __init__(self, binary, root):
        require(ssl.HAS_TLSv1_3, "management trial requires Python linked with TLS 1.3 support")
        self.root = root
        self.binary = binary
        self.env = {"HOME": str(root), "KUBECONFIG": str(root / "empty"), "PATH": os.environ["PATH"]}
        (root / "empty").touch()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        host = f"127.0.0.1:{self.port}"
        self.pins = {}
        self.contexts = {}
        (root / "ca.cnf").write_text("[req]\ndistinguished_name=dn\nx509_extensions=ca\n"
                                    "[dn]\nCN=trial\n[ca]\nbasicConstraints=critical,CA:TRUE,pathlen:0\n"
                                    "keyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n")
        self.openssl("req", "-config", "ca.cnf", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                     "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=trial")
        self.certificate("server", 1, "serverAuth")
        for n, (name, role) in enumerate([("ops", "operator"), ("mira", "owner"),
                                          ("ana", "requester"), ("lee", "reviewer"),
                                          ("unassigned", "human"), ("ren", "owner"),
                                          ("support", "service"), ("custodian", "recovery")], 2):
            self.enroll(name, role, n)
        self.transport = {"purpose": "management", "listen": host, "serverCert": "server.pem",
                          "serverKey": "server.key", "clientCa": "ca.pem", "allowedHosts": [host],
                          "allowedOrigins": [ORIGIN], "enrollmentDb": "enrollment.db",
                          "a2a": {"authority": host, "requesters": ["user/ana"]}}
        self.configure()
        self.site = {"tenant": TENANT, "profile": "management", "tlsConfig": "tls.json",
                     "database": "journal.db", "engine": "cedar",
                     "childRights": ["child.create", "child.allocate", "child.retire"]}
        (root / "site.json").write_text(json.dumps(self.site))

    def openssl(self, *args):
        return subprocess.run(["openssl", *args], cwd=self.root, capture_output=True,
                              timeout=15, check=True).stdout

    def certificate(self, name, serial, usage):
        self.openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", name + ".key",
                     "-out", "req.csr", "-subj", "/CN=" + name)
        (self.root / "ext").write_text("basicConstraints=critical,CA:FALSE\n"
                                       "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n"
                                       "keyUsage=critical,digitalSignature\n"
                                       "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=" + usage + "\n")
        self.openssl("x509", "-req", "-in", "req.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
                     "-set_serial", str(serial), "-days", "1", "-extfile", "ext", "-out", name + ".pem")

    def enroll(self, name, role, serial):
        self.certificate(name, serial, "clientAuth")
        der = self.openssl("x509", "-in", name + ".pem", "-outform", "DER")
        subject = {"support": "agent/support", "custodian": "service/recovery"}.get(name, "user/" + name)
        self.pins[name] = {"tenant": TENANT, "subject": subject, "role": role,
                           "sha256": hashlib.sha256(der).hexdigest()}
        if role not in ("service", "recovery"):
            self.pins[name]["verifiedAt"] = int(time.time())
        ctx = ssl.create_default_context(cafile=str(self.root / "ca.pem"))
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        ctx.verify_flags |= ssl.VERIFY_X509_STRICT
        ctx.load_cert_chain(self.root / (name + ".pem"), self.root / (name + ".key"))
        self.contexts[name] = ctx

    def configure(self):
        self.transport["identities"] = list(self.pins.values())
        (self.root / "tls.json").write_text(json.dumps(self.transport))

    def request(self, user, path, data=None, expected=200, version="1.0"):
        headers = {"Content-Type": "application/json"}
        if path == "a2a":
            headers["A2A-Version"] = version
        if path == "/mcp":
            headers.update({"Origin": ORIGIN, "MCP-Protocol-Version": "2025-06-18",
                            "Accept": "application/json, text/event-stream"})
        else:
            path = "/v1alpha1/" + path
        conn = http.client.HTTPSConnection("127.0.0.1", self.port, timeout=6, context=self.contexts[user])
        try:
            conn.request("GET" if data is None else "POST", path,
                         None if data is None else json.dumps(data), headers)
            response = conn.getresponse()
            require(response.status == expected, f"{user} {path} returned {response.status}, wanted {expected}")
            require(response.getheader("cache-control") == "no-store", "missing cache control")
            return json.loads(response.read(1024 * 1024))
        finally:
            conn.close()

    def tool(self, name, args):
        message = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": name, "arguments": args}}
        result = self.request("ana", "/mcp", message)["result"]
        require(not result.get("isError"), "MCP request refused")
        return result["structuredContent"]

    def check(self, expect_success):
        result = subprocess.run([self.binary, "preflight", "--config", "site.json"],
                                cwd=self.root, env=self.env, timeout=10, capture_output=True)
        require((result.returncode == 0) == expect_success, "unexpected preflight result")
        return json.loads(result.stdout) if expect_success else None

    @contextmanager
    def started(self):
        process = subprocess.Popen([self.binary, "coordinator", "--config", "site.json"],
                                   env=self.env, cwd=self.root)
        try:
            for _ in range(100):
                require(process.poll() is None, "coordinator stopped")
                try:
                    settings = self.request("ops", "integrations")
                    break
                except ConnectionRefusedError:
                    time.sleep(0.05)
            else:
                raise RuntimeError("coordinator did not start")
            yield settings
            require(process.poll() is None, "unexpected coordinator exit")
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)

    def reserve_child(self, change, current):
        now = int(time.time())
        template = {"revision": 1, "expires": now + 600, "maxLifetimeSecs": 300, "maxDepth": 1,
                    "maxDescendants": 2, "maxLive": 1, "computeMs": 1000, "micros": 12, "retire": True}
        pin = self.request("mira", change, {"change": "acceptChildTemplate", "revision": current,
                                            "template": template}, 202)["digest"]
        view = self.request("lee", change, {"change": "inspectChildTemplate"})
        require(view["digest"] == pin and not view["executionGranted"] and
                all(view["template"][k] == v for k, v in template.items()), "changed child terms")
        operation = {"change": "childCommand", "revision": 1, "requestKey": "child-1",
                     "command": {"create": {"expires": now + 120, "computeMs": 200, "micros": 7}}}
        self.request("support", change, operation, 403)
        vote = {"change": "reviewChildTemplate", "revision": 1, "digest": pin}
        self.request("mira", change, vote, 403)
        self.request("lee", change, dict(vote, digest="0" * 64), 409)
        self.request("lee", change, vote)
        self.request("ops", change, operation, 403)
        created = self.request("support", change, operation)
        child = created["outcome"]["reserved"]
        require(not created["executionGranted"] and child.startswith("child/"), "invalid reservation")
        require(self.request("support", change, operation) == created, "reservation replay")
        self.request("support", change, dict(operation, requestKey="child-2"), 429)
        self.request("support", change, {"change": "childCommand", "revision": 1,
                                         "requestKey": "stop-1", "command": {"retire": child}})
        receipt = {"change": "settleChild", "child": child, "receipt": "closed-1",
                   "computeMs": 0, "micros": 0}
        self.request("support", change, receipt, 403)
        require(self.request("custodian", change, receipt)["recorded"], "missing zero receipt")
        return operation, receipt

    def tasks(self, proposal, key):
        card = self.request("ana", "a2a/card")
        require(card["supportedInterfaces"][0]["protocolVersion"] == "1.0", "unsupported A2A binding")
        self.request("lee", "a2a/card", expected=403)
        def rpc(method, params):
            return self.request("ana", "a2a", {"jsonrpc": "2.0", "id": 12, "method": method, "params": params})
        self.request("ana", "a2a", {}, 403, version="0.3")
        message = {"messageId": proposal["requestKey"], "role": "ROLE_USER", "parts": [{"data": proposal}]}
        params = {"message": message}
        task = rpc("SendMessage", params)["result"]["task"]
        require(task["id"] == key and task["status"]["state"] == "TASK_STATE_INPUT_REQUIRED",
                "task alias did not preserve the operation")
        require(rpc("GetTask", {"id": key})["result"] == task and
                rpc("ListTasks", {})["result"]["tasks"] == [task], "inconsistent inbox")
        require("error" in rpc("SendMessage", dict(params, configuration={"pushNotificationConfig":
                {"url": "https://invalid.example"}})), "untrusted callback admitted")
        require("error" in rpc("SendMessage", {"message": dict(message, taskId=key, contextId="another")}),
                "different task context admitted")
        require("error" in rpc("GetTask", {"id": "unknown"}), "missing task was accessible")
        require("error" in rpc("SendMessage", {"message": dict(message, parts=[{"url": "https://invalid.example"}])}),
                "arbitrary artifact retrieval admitted")
        second = dict(proposal, requestKey="separate-inbox")
        fresh = dict(message, messageId=second["requestKey"], parts=[{"data": second}])
        received = rpc("SendMessage", {"message": fresh})["result"]["task"]
        canceled = rpc("CancelTask", {"id": received["id"]})["result"]
        require(canceled["status"]["state"] == "TASK_STATE_CANCELED" and
                rpc("CancelTask", {"id": received["id"]})["result"] == canceled, "task cancellation replay")
        return {"message": dict(message, taskId=key, contextId=task["contextId"])}

    def run(self):
        preview = self.check(True)
        require(not list(self.root.glob("*.db*")), "preflight wrote state")
        with self.started() as info:
            require(not info["dispatch"] and not info["permissions"] and
                    all(info[k] == v for k, v in preview.items()), "unexpected integration")
            invite = self.request("ops", "invitations", {"subject": "user/mira"})
            self.request("mira", "invitations/accept", {"token": invite["token"]})
            for actor in ["agent/support", "service/inventory", "service/stock"]:
                staged = self.request("ops", "actors", {"actor": actor, "owner": "user/mira",
                                                       "requestKey": actor}, 202)
                self.request("mira", f"ownership/{staged['id']}/accept", {"revision": staged["revision"]})
            self.request("unassigned", "requests", expected=403)
            proposal = {"requestKey": "west", "action": "inventory.reserve@1",
                        "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
                        "arguments": {"sku": "SKU-42", "quantity": 3},
                        "purpose": {"id": "fulfil-R-17", "revision": 1}}
            pending = self.tool("operation_propose", proposal)
            require(pending["status"] == "pending", "missing review")
            key = pending["operationId"]
            resume = self.tasks(proposal, key)
            path = "requests/" + key
            review = self.request("lee", path)
            vote = {"revision": review["revision"], "digest": review["digest"], "decision": "approve"}
            self.request("ana", path + "/decisions", vote, 403)
            self.request("lee", path + "/decisions", vote)
            change = "actors/support/changes"
            inspect = {"change": "inspectGovernance"}
            authority = self.request("mira", change, inspect)
            sharing = {"type": "sharing", "group": "group/support", "enabled": True,
                       "expiresAt": int(time.time()) + 600}
            staged = self.request("mira", change, {"change": "proposeGovernance", "revision": authority["revision"],
                                                   "reason": "support shift", "amendment": sharing}, 202)
            require(staged["impact"]["callersAdded"] == ["user/ben"] and
                    not staged["impact"]["executionRightsChanged"], "ambiguous governance impact")
            self.request("ana", change, inspect, 403)
        self.transport["serverKey"] = "ana.key"
        self.configure()
        self.check(False)
        self.transport["serverKey"] = "server.key"
        self.contexts["old"] = self.contexts["lee"]
        self.enroll("lee", "reviewer", 10)
        self.configure()
        with self.started():
            self.request("old", path, expected=403)
            continued = self.request("ana", "a2a", {"jsonrpc": "2.0", "id": 13, "method": "SendMessage",
                                                       "params": resume})["result"]["task"]
            require(continued["id"] == key and continued["status"]["state"] == "TASK_STATE_COMPLETED" and
                    not continued["metadata"]["effectConfirmed"], "approval was mistaken for a provider receipt")
            self.request("lee", path)
            op = self.tool("operation_get", {"id": key})
            require(op["status"] == "approved" and op["digest"] == review["digest"] and
                    not any(op["balances"].values()) and not op["receipts"], "restart altered review or charged")
            self.request("ana", "runs/" + key + "/cancel", {"revision": op["revision"]})
            invite = self.request("ops", "invitations", {"subject": "user/ren"})
            self.request("ren", "invitations/accept", {"token": invite["token"]})
            inspection = self.request("lee", change, inspect)
            require(inspection["pending"] == staged and not inspection["shared"], "premature or lost sharing")
            decision = {"change": "reviewGovernance", "revision": inspection["revision"],
                        "digest": staged["digest"], "decision": "approve"}
            self.request("mira", change, decision, 403)
            self.request("lee", change, dict(decision, digest="0" * 64), 409)
            # Cancelling the run changed the impact since the first preview.
            self.request("lee", change, decision, 409)
            self.request("lee", change, dict(decision, decision="refuse"))
            refreshed = self.request("mira", change, {"change": "proposeGovernance", "revision": inspection["revision"],
                                                      "reason": "support shift", "amendment": sharing}, 202)
            require(refreshed["impact"]["pendingWork"] < staged["impact"]["pendingWork"], "stale impact")
            decision["digest"] = refreshed["digest"]
            activated = self.request("lee", change, decision)
            self.request("lee", change, decision, 409)
            require(self.request("mira", change, inspect)["shared"] == ["group/support"], "grant missing")
            withdrawn = self.request("mira", change, {"change": "revokeGovernance", "reason": "shift ended",
                                                       "revision": activated["revision"],
                                                       "amendment": {"type": "sharing", "group": "group/support",
                                                                     "enabled": False}})
            require(withdrawn["impact"]["callersRemoved"] == ["user/ben"], "standing access survived")
            current = self.request("mira", "integrations")["ownershipRevision"]
            reservation, receipt = self.reserve_child(change, current)
            nominee = self.request("mira", change, {
                "change": "nominate", "revision": current, "successor": "user/ren",
                "trigger": "planned", "expiresAt": int(time.time()) + 300,
            }, 202)
            acceptance = {"change": "acceptSuccession", "revision": current, "id": nominee["id"]}
            self.request("mira", change, acceptance, 403)
        with self.started() as info:
            require(info["owners"]["agent/support"] == "user/mira", "premature transfer")
            accepted = self.request("ren", change, acceptance)
            require(accepted["status"] == "transferred" and accepted["revision"] > current,
                    "ownership handoff failed")
            self.request("support", change, dict(reservation, requestKey="child-3"), 403)
            require(not self.request("custodian", change, receipt)["recorded"], "settled twice")
            require(not self.request("ren", change, inspect)["shared"], "revocation rolled back")
            owners = self.request("ren", "integrations")["owners"]
            require(owners == {"agent/support": "user/ren", "service/inventory": "user/mira",
                               "service/stock": "user/mira"}, "transfer affected a different actor")
            self.request("mira", change, {"change": "revoke", "revision": accepted["revision"]}, 403)
            require(self.tool("operation_get", {"id": key})["status"] == "cancelled", "lost cancellation")
            require(self.request("ops", "events?cursor=0")["items"], "no audit evidence")
        return {"profile": "management", "engine": "cedar", "starts": 3, "claims": 0,
                "sharing": "reviewed then revoked", "rotation": "old pin refused", "status": "cancelled", "supportOwner": "user/ren",
                "childReservations": 1, "childExecutions": 0}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="actors-management-") as folder:
        print(json.dumps(Trial(args.binary.resolve(strict=True), Path(folder)).run()))
