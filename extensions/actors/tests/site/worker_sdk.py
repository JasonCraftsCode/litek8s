#!/usr/bin/env python3
"""Run a native worker against a synthetic TLS gateway in a disposable Linux guest.

See deploy/worker.md. The guest must already have the worker image's files,
empty scratch and the exact fake projection. No cluster or real keys are used.
"""

import json
import ssl
import subprocess
import threading
import time
from argparse import ArgumentParser
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, HTTPServer
from ipaddress import IPv4Address, IPv4Network
from pathlib import Path


def require(ok):
    if not ok:
        raise ValueError("worker protocol or isolation check failed")


def digest(value):
    return (
        "sha256:"
        + sha256(
            json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
        ).hexdigest()
    )


def tool(operation, **fields):
    return {
        "name": operation,
        "inputSchema": {
            "type": "object",
            "additionalProperties": False,
            "required": list(fields),
            "properties": {key: dict(type="string", **v) for key, v in fields.items()},
        },
    }


TOOLS = [
    tool("read_file", path={"enum": ["src/lib.rs", "tests/stock.rs"]}),
    tool(
        "propose_patch",
        path={"enum": ["src/lib.rs"]},
        before={"minLength": 1, "maxLength": 4096},
        after={"maxLength": 4096},
    ),
    tool("request_test", recipe={"enum": ["rust-test@3"]}),
]
STEPS = [
    ("read_file", {"path": "src/lib.rs"}, "pub const STOCK: u8 = 2;"),
    ("read_file", {"path": "tests/stock.rs"}, "assert_eq!(STOCK, 3);"),
    (
        "propose_patch",
        {"path": "src/lib.rs", "before": "2", "after": "3"},
        digest("patch"),
    ),
    ("request_test", {"recipe": "rust-test@3"}, digest("request")),
]


def dialogue(revision, deadline, empty=False):
    """Pairs of exact requests and replies, fixed before launching the image."""
    prefix = "workspace_" if revision == "pi@1" else ""
    tools, steps = TOOLS.copy(), STEPS.copy()
    if revision == "goose-managed@1":
        tools.append(tool("load_skill", name={"enum": ["stock-check"]}))
        steps.insert(0, ("load_skill", {"name": "stock-check"}, "Review only the stock file."))
    if empty:
        tools, steps = [], []
    identity = {"run": "development", "generation": 3}
    catalog = dict(
        **identity,
        scope=digest("scope"),
        attempt="review-8",
        revision=19,
        expiresAt=deadline,
        model="code-review",
        tools=[
            dict(
                server="workspace",
                audience="litek8s.dev/actors/workspace",
                protocol="2026-07-28",
                **item,
            )
            for item in tools
        ],
    )
    plan = dict(
        **identity,
        attempt="review-8",
        harness=revision,
        input="Review both files.",
        deadline=deadline,
        catalog=catalog,
        catalogDigest=digest(catalog),
        snapshotDigest=digest("snapshot"),
    )
    frames = [({"kind": "ready", "harness": revision}, {"ready": True, "plan": plan})]

    def send(kind, reply, **fields):
        frames.append(
            (dict(kind=kind, sequence=len(frames), **identity, **fields), reply)
        )

    def mcp(method, params, **response):
        rpc = {"jsonrpc": "2.0", "id": len(frames)}
        send(
            "mcp",
            {"response": dict(**rpc, result=dict(resultType="complete", **response))},
            request=dict(**rpc, method=method, params=params),
        )

    mcp("tools/list", {}, tools=tools)
    send("progress", {"accepted": True}, stage="started")
    surface = {
        "model": "code-review",
        "tools": [
            {"name": prefix + item["name"], "parameters": item["inputSchema"]}
            for item in tools
        ],
    }
    for name, args, text in steps:
        send(
            "model",
            {"reply": {"tool": {"name": prefix + name, "arguments": args}}},
            surface=surface,
        )
        mcp(
            "tools/call",
            {"name": name, "arguments": args},
            content=[{"type": "text", "text": text}],
        )
    send("model", {"reply": {"output": "reviewed"}}, surface=surface)
    send("result", {"accepted": True}, output="reviewed")
    return frames


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        server = self.server
        server.calls += 1
        require(
            self.path == "/v1alpha1/operations"
            and self.headers["Authorization"] == "Bearer a.fake.sig"
        )
        size = int(self.headers["Content-Length"])
        require(0 < size <= 16384)
        expected, response = server.frames[server.calls - 1]
        require(
            json.loads(self.rfile.read(size))
            == {"attempt": "review-8", "worker": expected}
        )
        server.verified += 1
        denied = server.cancel and server.calls == 6
        body = json.dumps({} if denied else response).encode()
        self.send_response(403 if denied else 200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = ArgumentParser(description=__doc__)
    for arg in ("binary", "cert", "key"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    require(Path("/var/run/litek8s/egress/token").read_bytes() == b"a.fake.sig")
    config = json.loads(Path("/etc/actors/worker.json").read_text())
    revision = config["harness"]
    require(revision in ("rig@1", "pi@1", "goose-managed@1"))
    host, port = config["bridge"].split(":")
    require(
        any(
            IPv4Address(host) in IPv4Network(net)
            for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")
        )
    )
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(args.cert, args.key)
    for cancel, empty in [(False, False), (True, False), (False, True)]:
        require(not any(Path("/workspace").iterdir()))
        deadline = int(time.time()) + 90
        with HTTPServer((host, int(port)), Handler) as server:
            server.calls = server.verified = 0
            server.cancel = cancel
            server.frames = dialogue(revision, deadline, empty)
            server.socket = ctx.wrap_socket(server.socket, server_side=True)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                worker = subprocess.run(
                    [
                        args.binary,
                        "worker",
                        "--attempt",
                        "review-8",
                        "--deadline",
                        str(deadline),
                        "--bridge",
                        config["bridge"],
                    ],
                    check=False,
                    timeout=45,
                    capture_output=True,
                )
            finally:
                server.shutdown()
                thread.join()
            require(worker.returncode == (1 if cancel else 0))
            require(
                server.calls == server.verified == (6 if cancel else len(server.frames))
            )
            require(not worker.stdout and not any(Path("/workspace").iterdir()))
            print(
                json.dumps(
                    {
                        "harness": revision,
                        "revoked": cancel,
                        "empty": empty,
                        "verified": server.verified,
                    }
                )
            )


if __name__ == "__main__":
    main()
