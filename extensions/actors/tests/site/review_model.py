#!/usr/bin/env python3
"""Private, zero-charge chat fixture for isolated optimized release trials.

Run `python3 -IB tests/site/review_model.py --port 9443 --ca ca.pem
--cert server.pem --key server.key --client-cert model-client.pem
--script turns.json`. Use a private literal --host to bind a site interface.
The site pins this origin and the client identity. Only that leaf can call it.
Use disposable keys and synthetic data. This fixture never launches a build
or measures a process. The trial must verify the actor release independently.

Example turns.json (canonical names also work with the Pi prefix)
[
  {"tool":{"name":"read_file","arguments":{"path":"src/lib.rs"}}},
  {"tool":{"name":"propose_patch","arguments":{"path":"src/lib.rs","before":"a","after":"b"}}},
  {"tool":{"name":"request_test","arguments":{"recipe":"rust-test@3"}}},
  {"output":"Ready for review"}
]

An attempt starts with an empty history. Each new request must carry the
preceding tool calls and results. Counters are synthetic. Stdout emits JSON
lines with the listening port and cumulative call count, never task content.
"""
import argparse
import json
import re
import ssl
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, HTTPServer
from ipaddress import IPv4Address, IPv4Network
from pathlib import Path

TOOLS = {"read_file", "propose_patch", "request_test", "load_skill"}


def require(ok):
    if not ok:
        raise ValueError("unexpected private model request or script")


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def check_script(script):
    require(isinstance(script, list) and 1 <= len(script) <= 33)
    for item in script[:-1]:
        require(isinstance(item, dict) and set(item) - {"expectedText"} == {"tool"})
        if "expectedText" in item:
            require(isinstance(item["expectedText"], str))
        tool = item["tool"]
        require(set(tool) == {"name", "arguments"} and tool["name"] in TOOLS
                and isinstance(tool["arguments"], dict))
    require(set(script[-1]) == {"output"} and isinstance(script[-1]["output"], str)
            and 0 < len(script[-1]["output"].encode()) <= 4096)


def catalog(request):
    tools = request.get("tools", [])
    require(isinstance(tools, list))
    if tools:
        require(request["parallel_tool_calls"] is False)
    else:
        require("tools" not in request and "parallel_tool_calls" not in request)
    names = {}
    prefixes = set()
    for entry in tools:
        fn = entry["function"]
        require(set(entry) == {"type", "function"} and entry["type"] == "function"
                and set(fn) == {"name", "parameters"})
        name = fn["name"].removeprefix("workspace_")
        require(name in TOOLS and name not in names)
        prefixes.add(fn["name"] != name)
        schema = fn["parameters"]
        require(schema["type"] == "object" and schema["additionalProperties"] is False)
        names[name] = fn["name"]
    require(len(prefixes) <= 1)
    return names


def complete(script, request):
    """Derive the position from the transcript so attempts never share state."""
    require(set(request) <= {"model", "messages", "tools", "stream", "parallel_tool_calls",
                             "max_completion_tokens", "metadata"})
    meta = request["metadata"]
    operation = meta["operation"]
    require(re.fullmatch(r"[A-Za-z0-9._-]{1,128}", operation)
            and meta == {"operation": operation, "max_charge_micros": "0", "max_prompt_tokens": "32768"}
            and request["model"] == "code-review" and request["stream"] is False
            and request["max_completion_tokens"] == 2048)
    names = catalog(request)
    messages = request["messages"]
    turn = len(messages) // 2
    require(len(messages) % 2 == 1 and turn < len(script)
            and set(messages[0]) == {"role", "content"} and messages[0]["role"] == "user"
            and isinstance(messages[0]["content"], str))
    for i in range(turn):
        previous = script[i]["tool"]
        assistant, result = messages[2 * i + 1:2 * i + 3]
        call, = assistant["tool_calls"]
        require(assistant["role"] == "assistant" and call["type"] == "function"
                and call["function"]["name"] == names[previous["name"]]
                and json.loads(call["function"]["arguments"], object_pairs_hook=unique) == previous["arguments"]
                and result["role"] == "tool" and result["tool_call_id"] == call["id"]
                and isinstance(json.loads(result["content"], object_pairs_hook=unique), dict))
        if "expectedText" in script[i]:
            require(json.loads(result["content"])["content"] == [
                {"type": "text", "text": script[i]["expectedText"]}])
    item = script[turn]
    if "tool" in item:
        tool = item["tool"]
        function = {"name": names[tool["name"]], "arguments": json.dumps(tool["arguments"], ensure_ascii=False)}
        message = {"role": "assistant", "content": None, "tool_calls": [
            {"type": "function", "id": f"call_{turn}", "function": function}]}
        finish = "tool_calls"
    else:
        message = {"role": "assistant", "content": item["output"]}
        finish = "stop"
    response = {
        "id": sha256(operation.encode()).hexdigest(), "object": "chat.completion", "model": "code-review",
        "choices": [{"index": 0, "message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 10 + turn, "completion_tokens": 4, "total_tokens": 14 + turn,
                  "charged_micros": 0},
    }
    return response, turn


def listener(host, port, ca, cert, key, client_cert, script):
    check_script(script)
    address = IPv4Address(host)
    require(address.is_loopback or any(address in IPv4Network(cidr)
                                       for cidr in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))
    # The deployment may provide the same certificate-first bundle used
    # by the Rust client. Pin only its first leaf.
    pem, end, _ = client_cert.read_text().partition("-----END CERTIFICATE-----")
    leaf = ssl.PEM_cert_to_DER_cert(pem + end)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(cert, key)
    ctx.load_verify_locations(cafile=str(ca))
    ctx.verify_mode = ssl.CERT_REQUIRED

    class Site(HTTPServer):
        calls = 0

        def get_request(self):
            sock, addr = super().get_request()
            sock.settimeout(3)
            return ctx.wrap_socket(sock, server_side=True), addr

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            if self.connection.getpeercert(binary_form=True) != leaf:
                self.send_error(403)
                return
            self.server.calls += 1
            try:
                require(self.path == "/v1/chat/completions"
                        and self.headers.get_all("Content-Type") == ["application/json"]
                        and all(name not in self.headers for name in (
                            "Transfer-Encoding", "Content-Encoding", "Authorization", "Cookie")))
                length, = self.headers.get_all("Content-Length", [])
                require(0 < int(length) <= 65536)
                payload = self.rfile.read(int(length))
                require(len(payload) == int(length))
                body, turn = complete(script, json.loads(payload, object_pairs_hook=unique))
            except (ValueError, TypeError, AttributeError, KeyError, IndexError, RecursionError):
                print(json.dumps({"calls": self.server.calls, "rejected": True}), flush=True)
                self.send_error(400)
                return
            print(json.dumps({"calls": self.server.calls, "turn": turn + 1}), flush=True)
            encoded = json.dumps(body).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

    return Site((host, port), Handler)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--host", default="127.0.0.1")
    for flag in ["ca", "cert", "key", "client-cert", "script"]:
        parser.add_argument("--" + flag, type=Path, required=True)
    args = parser.parse_args()
    script = json.loads(args.script.read_text(), object_pairs_hook=unique)
    with listener(args.host, args.port, args.ca, args.cert, args.key, args.client_cert, script) as server:
        print(json.dumps({"port": server.server_port, "calls": 0}), flush=True)
        server.serve_forever()
