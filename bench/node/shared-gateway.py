"""Check one real Agentgateway against a trusted OCI Job in a disposable Linux guest.

The test uses the Job's projected token from its network namespace and local
synthetic backends. Neither the manager nor a real upstream account is needed.
"""

import argparse
import contextlib
import http.client
import http.server
import json
import os
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from egress import BRIDGE, pod, require, run
from probe import busybox_image

from agent_runs import CACHE, digest, measure

AUDIENCE = "litek8s.dev/agentgateway"
ACCOUNT = "agent-demo1"
ISSUER = "https://kubernetes.default.svc.cluster.local"
PORT = 8444
UPSTREAM = "192.0.2.44"


def mcp():
    """Minimal local MCP tool server over stdio, with no host operations."""
    for line in sys.stdin:
        rpc = json.loads(line)
        if "id" not in rpc:
            continue
        method = rpc["method"]
        if method == "initialize":
            result = {
                "protocolVersion": rpc["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "inventory", "version": "1"},
            }
        elif method == "tools/list":
            result = {
                "tools": [
                    {"name": name, "description": name, "inputSchema": {"type": "object"}}
                    for name in ("read_stock", "disabled")
                ]
            }
        elif method == "tools/call" and rpc["params"]["name"] == "read_stock":
            result = {"content": [{"type": "text", "text": "42"}]}
        else:
            result = {}
        print(json.dumps({"jsonrpc": "2.0", "id": rpc["id"], "result": result}), flush=True)


def client():
    token, other, wrong, unbound, ca, direct = json.loads(sys.stdin.readline())
    tls = ssl.create_default_context(cadata=ca)
    session = {}
    if sys.argv[1] == "--hold":
        with contextlib.closing(http.client.HTTPSConnection(BRIDGE, PORT, timeout=2, context=tls)) as conn:
            conn.request("GET", "/unknown")
            reply = conn.getresponse()
            require(reply.status == 404 and not reply.will_close, "expected a reusable gateway connection")
            reply.read()
            require(conn.sock is not None, "server closed the connection")
            print("connected", flush=True)
            require(sys.stdin.readline().strip() == "withdrawn", "no revocation signal")
            try:
                conn.request("GET", "/unknown")
                conn.getresponse()
            except (TimeoutError, ConnectionError, http.client.RemoteDisconnected):
                return
            raise RuntimeError("existing connection still usable after withdrawal")
    try:
        socket.create_connection((UPSTREAM, direct), timeout=1).close()
    except (TimeoutError, ConnectionRefusedError):
        pass
    else:
        raise RuntimeError("direct upstream access succeeded")
    if sys.argv[1] == "--revoked":
        try:
            socket.create_connection((BRIDGE, PORT), timeout=1).close()
        except (TimeoutError, ConnectionRefusedError):
            return
        raise RuntimeError("revoked workload still has a route")

    def request(path, body=None, bearer=token, expected=(200,)):
        headers = {
            "Authorization": "Bearer " + bearer,
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        if path == "/mcp":
            headers.update(session)
        conn = http.client.HTTPSConnection(BRIDGE, PORT, timeout=8, context=tls)
        with contextlib.closing(conn):
            conn.request(
                "GET" if body is None else "POST",
                path,
                json.dumps(body) if body is not None else None,
                headers,
            )
            reply = conn.getresponse()
            require(reply.status in expected, f"{path} expected {expected}, got {reply.status}")
            if reply.status == 400:
                return json.loads(reply.read(65536))
            if reply.status != 200:
                return
            if reply.getheader("Mcp-Session-Id"):
                session["Mcp-Session-Id"] = reply.getheader("Mcp-Session-Id")
            if reply.getheader("Content-Type", "").startswith("text/event-stream"):
                for line in reply:
                    if line.startswith(b"data:"):
                        return json.loads(line[5:])
                raise RuntimeError("empty event stream")
            return json.loads(reply.read(65536))

    for invalid in ("invalid", other, wrong, unbound):
        request("/inventory", bearer=invalid, expected=(401, 403))
    require(request("/inventory") == {"count": 42}, "API response")
    if sys.argv[1] == "--rotated":
        return
    request("/inventory", expected=(429,))
    completion = request(
        "/v1/chat/completions", {"model": "public", "messages": [{"role": "user", "content": "count"}]}
    )
    require(completion["choices"][0]["message"]["content"] == "42", "chat response")

    def rpc(number, method, **params):
        response = request("/mcp", {"jsonrpc": "2.0", "id": number, "method": method, "params": params})
        require(response.get("id") == number and "result" in response, f"{method} failed")
        return response["result"]

    info = rpc(
        1,
        "initialize",
        protocolVersion="2025-06-18",
        capabilities={},
        clientInfo={"name": "trial", "version": "1"},
    )
    session["MCP-Protocol-Version"] = info["protocolVersion"]
    request("/mcp", {"jsonrpc": "2.0", "method": "notifications/initialized"}, expected=(202, 204))
    tools = rpc(2, "tools/list")["tools"]
    require([t["name"] for t in tools] == ["read_stock"], "tool authorization did not narrow the catalog")
    require(rpc(3, "tools/call", name="read_stock", arguments={})["content"][0]["text"] == "42", "tool call")
    denied = request(
        "/mcp",
        {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "disabled", "arguments": {}}},
        expected=(400,),
    )
    require(
        denied["id"] == 4
        and denied["error"]["code"] == -32602
        and denied["error"]["message"] == "unknown resource",
        "disabled tool was not hidden",
    )
    request("/unknown", expected=(404,))
    # Cancel after the first payload byte, while the provider still has
    # work outstanding. Never infer cancellation from a client error.
    with contextlib.closing(http.client.HTTPSConnection(BRIDGE, PORT, timeout=4, context=tls)) as conn:
        conn.request("GET", "/stream", headers={"Authorization": "Bearer " + token})
        with conn.getresponse() as reply:
            require(reply.status == 200 and reply.read(1) == b"x", "no active streamed response")


def configuration(root, backend, key, identity):
    # Each instance authorizes one exact service account and Pod UID.
    policies = {
        "jwtAuth": {"issuer": ISSUER, "audiences": [AUDIENCE], "jwks": {"file": str(root / "keys.json")}},
        "authorization": {"rules": [identity]},
    }
    auth = {"backendAuth": {"key": {"value": key}}}
    inventory = {"host": backend, "policies": auth}
    ai = {
        "ai": {
            "groups": [
                {
                    "providers": [
                        {
                            "name": "trial",
                            "hostOverride": backend,
                            "provider": {"openAI": {"model": "private"}},
                            "policies": auth,
                        }
                    ]
                }
            ]
        }
    }
    tools = {
        "mcp": {
            "targets": [
                {
                    "name": "test",
                    "stdio": {"cmd": sys.executable, "args": [str(Path(__file__).resolve()), "--tools"]},
                }
            ]
        }
    }

    def route(path, target, **limits):
        return {
            "matches": [{"path": {"exact": path}}],
            "policies": {**policies, **limits},
            "backends": [target],
        }

    routes = [
        route(
            "/inventory",
            inventory,
            localRateLimit=[{"maxTokens": 1, "tokensPerFill": 1, "fillInterval": "60s"}],
        ),
        route("/stream", inventory),
        route("/v1/chat/completions", ai),
        route("/mcp", tools, mcpAuthorization={"rules": ['mcp.tool.name == "read_stock"']}),
    ]
    listener = {
        "protocol": "HTTPS",
        "tls": {"key": str(root / "key.pem"), "cert": str(root / "cert.pem")},
        "routes": routes,
    }
    return {
        "config": {"adminAddr": "off", "statsAddr": "off", "readinessAddr": "off", "workerThreads": 1},
        "binds": [{"port": PORT, "listeners": [listener]}],
    }


def exercise(root, args, server, shared, windows):
    cfg = root / "config"
    key = secrets.token_hex(32)
    calls = []
    cancelled = threading.Event()

    def k(*cmd, data=None):
        return run(
            "kubectl",
            "--kubeconfig",
            cfg,
            "--cache-dir",
            root / "cache",
            "--request-timeout=5s",
            *cmd,
            data=data,
        )

    class Backend(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def answer(self, response):
            calls.append((self.path, self.headers.get_all("Authorization") == ["Bearer " + key]))
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(response).encode())

        def do_GET(self):
            if self.path != "/stream":
                self.answer({"count": 42})
                return
            calls.append((self.path, self.headers.get_all("Authorization") == ["Bearer " + key]))
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", "1048576")
            self.end_headers()
            self.connection.settimeout(4)
            try:
                self.wfile.write(b"x" * 16384)
                if self.connection.recv(1) == b"":
                    cancelled.set()
            except (ConnectionResetError, BrokenPipeError):
                cancelled.set()

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            require(body["model"] == "private", "gateway failed to map model")
            self.answer(
                {
                    "id": "local",
                    "object": "chat.completion",
                    "created": int(time.time()),
                    "model": "private",
                    "choices": [
                        {
                            "index": 0,
                            "message": {"role": "assistant", "content": "42"},
                            "finish_reason": "stop",
                        }
                    ],
                    "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 3},
                }
            )

    for _ in range(100):
        require(server.poll() is None, "server exited")
        if cfg.exists():
            try:
                if k("get", "--raw=/readyz").strip() == "ok":
                    break
            except RuntimeError:
                pass
        time.sleep(0.2)
    else:
        raise RuntimeError("server unavailable")
    require(k("config", "current-context").strip() == "litek8s", "unexpected context")
    (root / "keys.json").write_text(k("get", "--raw=/openid/v1/jwks"))
    k("create", "ns", "demo")
    k("annotate", "ns", "demo", "litek8s.dev/trusted-agent-image=" + busybox_image(os.uname().machine))
    if shared:
        k(
            "annotate",
            "ns",
            "demo",
            "litek8s.dev/trusted-agent-route=tools",
            "litek8s.dev/trusted-agent-gateway=agentgateway",
        )
    k("-n", "demo", "create", "sa", "other")
    policy = {
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {"name": "trial", "namespace": "demo"},
        "spec": {
            "podSelector": {},
            "policyTypes": ["Egress"],
            "egress": [
                {"to": [{"ipBlock": {"cidr": BRIDGE + "/32"}}], "ports": [{"protocol": "TCP", "port": PORT}]}
            ],
        },
    }
    if shared:
        k("create", "-f", "-", data=json.dumps(policy))
    spec = pod()["spec"]
    spec["serviceAccountName"] = ACCOUNT
    spec["containers"][0]["image"] = busybox_image(os.uname().machine)
    spec["volumes"][0]["projected"]["sources"] = [
        {"serviceAccountToken": {"audience": AUDIENCE, "expirationSeconds": 600, "path": "token"}}
    ]
    job = {
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "namespace": "demo",
            "name": ACCOUNT,
            "annotations": {"litek8s.dev/run-id": "example-run", "litek8s.dev/attempt-id": "demo1"},
        },
        "spec": {
            "activeDeadlineSeconds": 120,
            "backoffLimit": 0,
            "suspend": True,
            "template": {
                "metadata": {"annotations": {"litek8s.dev/egress-route": "tools"}},
                "spec": {**spec, "restartPolicy": "Never"},
            },
        },
    }
    if not shared:
        template = job["spec"]["template"]
        del template["metadata"]["annotations"], template["spec"]["volumes"]
        del template["spec"]["containers"][0]["volumeMounts"]
    job_uid = json.loads(k("create", "-f", "-", "-o", "json", data=json.dumps(job)))["metadata"]["uid"]
    k(
        "create",
        "-f",
        "-",
        data=json.dumps(
            {
                "apiVersion": "v1",
                "kind": "ServiceAccount",
                "automountServiceAccountToken": False,
                "metadata": {
                    "namespace": "demo",
                    "name": ACCOUNT,
                    "ownerReferences": [
                        {"apiVersion": "batch/v1", "kind": "Job", "name": ACCOUNT, "uid": job_uid}
                    ],
                },
            }
        ),
    )
    k("-n", "demo", "patch", "job", ACCOUNT, "--type=merge", "-p", '{"spec":{"suspend":false}}')
    for _ in range(100):
        pods = json.loads(k("-n", "demo", "get", "pods", "-o", "json"))["items"]
        if len(pods) == 1 and pods[0]["status"].get("phase") == "Running":
            break
        time.sleep(0.2)
    else:
        raise RuntimeError("Job pod failed to start")
    (netns,) = Path("/run/netns").glob("litek8s-*")
    name = pods[0]["metadata"]["name"]
    # Compare the very same sleeping Job with routing disabled and enabled.
    # Sample a stable interval, separately from startup, requests and teardown.
    time.sleep(2)
    start = time.monotonic_ns()
    time.sleep(61)
    windows.append((start, time.monotonic_ns()))
    if not shared:
        require(
            "litek8s.dev/egress-endpoint" not in pods[0]["metadata"].get("annotations", {}),
            "ordinary comparison unexpectedly routed",
        )
        return
    token = k("-n", "demo", "exec", name, "--", "cat", "/run/egress/token").strip()
    account = k("-n", "demo", "get", "sa", ACCOUNT, "-o", "jsonpath={.metadata.uid}")
    other = k("-n", "demo", "create", "token", "other", "--audience=" + AUDIENCE).strip()
    wrong = k("-n", "demo", "create", "token", ACCOUNT).strip()
    unbound = k("-n", "demo", "create", "token", ACCOUNT, "--audience=" + AUDIENCE).strip()
    uid = pods[0]["metadata"]["uid"]
    identity = (
        f'jwt.sub == "system:serviceaccount:demo:{ACCOUNT}" && '
        'jwt["litek8s.dev"].route == "tools" && jwt["litek8s.dev"].run == "example-run" && '
        f'jwt["litek8s.dev"].attempt == "demo1" && jwt["litek8s.dev"].jobUid == "{job_uid}" && '
        f'jwt["kubernetes.io"].serviceaccount.uid == "{account}" && jwt["kubernetes.io"].pod.uid == "{uid}"'
    )
    run(
        "openssl",
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-x509",
        "-nodes",
        "-subj",
        "/CN=trial",
        "-days",
        "1",
        "-addext",
        f"subjectAltName=IP:{BRIDGE}",
        "-keyout",
        root / "key.pem",
        "-out",
        root / "cert.pem",
    )
    run("ip", "addr", "add", UPSTREAM + "/32", "dev", "lo")
    with contextlib.ExitStack() as stack:
        stack.callback(run, "ip", "addr", "del", UPSTREAM + "/32", "dev", "lo")
        backend = stack.enter_context(http.server.HTTPServer((UPSTREAM, 0), Backend))
        threading.Thread(target=backend.serve_forever, daemon=True).start()
        config = root / "agentgateway.json"
        config.write_text(json.dumps(configuration(root, f"{UPSTREAM}:{backend.server_port}", key, identity)))
        config.chmod(0o600)
        cmd = [args.gateway, "-f", config]
        check = subprocess.run(
            [*cmd, "--validate-only"], cwd=root, capture_output=True, timeout=10, check=False
        )
        require(check.returncode == 0, check.stderr.decode().replace(key, "<redacted>")[-750:])

        def start_gateway():
            with (root / "gateway.log").open("ab") as log:
                process = subprocess.Popen(cmd, cwd=root, stdout=log, stderr=log)
            try:
                for _ in range(100):
                    require(process.poll() is None, "gateway failed to start")
                    try:
                        socket.create_connection((BRIDGE, PORT), 1).close()
                        return process
                    except OSError:
                        time.sleep(0.1)
                raise RuntimeError("gateway failed to listen")
            except BaseException:
                process.terminate()
                process.wait(timeout=10)
                raise

        gw = start_gateway()
        try:
            payload = json.dumps(
                [token, other, wrong, unbound, (root / "cert.pem").read_text(), backend.server_port]
            )
            # A permissive NetworkPolicy cannot widen the sandbox ceiling.
            k(
                "-n",
                "demo",
                "patch",
                "networkpolicy",
                "trial",
                "--type=merge",
                "-p",
                '{"spec":{"egress":[{}]}}',
            )
            require(
                pods[0]["metadata"]["annotations"]["litek8s.dev/egress-endpoint"] == f"{BRIDGE}:{PORT}"
                and "table netdev lkeg_" in run("nft", "list", "tables"),
                "missing guarded gateway endpoint",
            )
            run("nsenter", f"--net={netns}", "--", sys.executable, __file__, "--client", data=payload)
            require(cancelled.wait(3), "mock provider retained the cancelled stream")
            # Keep the permissive NetworkPolicy while the gateway is down.
            # A live upstream must still be unreachable from the client.
            gw.kill()
            gw.wait(timeout=10)
            socket.create_connection((UPSTREAM, backend.server_port), timeout=2).close()
            run("nsenter", f"--net={netns}", "--", sys.executable, __file__, "--revoked", data=payload)
            previous_key = key
            key = secrets.token_hex(32)
            config.write_text(
                json.dumps(configuration(root, f"{UPSTREAM}:{backend.server_port}", key, identity))
            )
            gw = start_gateway()
            run("nsenter", f"--net={netns}", "--", sys.executable, __file__, "--rotated", data=payload)
            held = stack.enter_context(
                subprocess.Popen(
                    ["nsenter", f"--net={netns}", "--", sys.executable, __file__, "--hold"],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    text=True,
                )
            )
            held.stdin.write(payload + "\n")
            held.stdin.flush()
            require(held.stdout.readline().strip() == "connected", "no live gateway connection")
            k("-n", "demo", "patch", "networkpolicy", "trial", "--type=merge", "-p", '{"spec":{"egress":[]}}')
            for _ in range(100):
                if "--dport 8444" not in run("iptables-save", "-t", "mangle"):
                    break
                time.sleep(0.1)
            held.communicate("withdrawn\n", timeout=6)
            require(held.returncode == 0, "withdrawal failed on a live connection")
            run("nsenter", f"--net={netns}", "--", sys.executable, __file__, "--revoked", data=payload)
            socket.create_connection((BRIDGE, PORT), timeout=2).close()
            socket.create_connection((UPSTREAM, backend.server_port), timeout=2).close()
            require(
                k("-n", "demo", "get", "pod", name, "-o", "jsonpath={.metadata.uid}") == uid,
                "different Pod after revocation",
            )
            require(
                calls
                == [
                    ("/inventory", True),
                    ("/v1/chat/completions", True),
                    ("/stream", True),
                    ("/inventory", True),
                ],
                "upstream path or authentication",
            )
            k("annotate", "ns", "demo", "litek8s.dev/trusted-agent-route-")
            for _ in range(100):
                if not netns.exists() and "table netdev lkeg_" not in run("nft", "list", "tables"):
                    break
                time.sleep(0.1)
            else:
                raise RuntimeError("approval withdrawal did not retire the sandbox")
        finally:
            gw.terminate()
            gw.wait(timeout=10)
            backend.shutdown()
        for path in [root / "server.log", root / "gateway.log"]:
            require(
                not any(
                    item in path.read_text() for item in (previous_key, key, token, other, wrong, unbound)
                ),
                "credentials in logs",
            )


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--disposable-vm", action="store_true", required=True)
    cli.add_argument("--evidence", type=Path)
    cli.add_argument("pair", type=Path)
    cli.add_argument("cache", type=Path)
    cli.add_argument("gateway", type=Path)
    args = cli.parse_args()
    require(os.getuid() == 0 and not any(Path("/run/netns").glob("litek8s-*")), "need a new disposable VM")
    cache, gateway = {
        "aarch64": (CACHE, "c80655859647440468679f93644503860ac232016ebda57364db57cfc22c4a5e"),
        "x86_64": (
            "5e29458e50f6795993fcb77249659ec25f7d35dba4c417815370f29f5d721737",
            "69ed119d794b772eaeab84e7384043a8557c3b336c7a1988284ad682549bb191",
        ),
    }[os.uname().machine]
    require(digest(args.cache) == "sha256:" + cache, "wrong image cache")
    require(digest(args.gateway) == "sha256:" + gateway, "unexpected gateway binary")
    files = {name: digest(args.pair / name) for name in ("litek8s", "litek8s-shim")}
    require(json.loads(run(args.gateway, "--version"))["version"] == "1.8.1", "wrong gateway version")
    require("LITEK8S_EGRESS_CONFIG" not in os.environ, "unexpected ambient routing configuration")
    ordinary, _ = trial(args, False)
    guarded, readings = trial(args, True)
    if args.evidence:
        with args.evidence.open("x") as out:
            json.dump(
                {
                    "binaries": files,
                    "ticks_per_second": os.sysconf("SC_CLK_TCK"),
                    "ordinary": ordinary,
                    "guarded": guarded,
                    "samples": readings,
                    "direct_denied": True,
                    "revoked_new_connections": True,
                    "blocked_established_requests": True,
                    "revoked_job_sandbox": True,
                    "guarded_route": True,
                    "provider_stream_closed": True,
                    "outage_denied": True,
                    "rotated_upstream_key": True,
                },
                out,
            )
    print("PASS Agentgateway 1.8.1 API, chat and MCP via the projected Job identity")


def trial(args, shared):
    with tempfile.TemporaryDirectory(dir="/var/lib/litek8s") as temp:
        root = Path(temp)
        images = root / "node/crun/images"
        images.mkdir(parents=True)
        run("tar", "-xf", args.cache, "-C", images)
        os.environ.update(
            LITEK8S_HOME=str(root / "home"), KUBECONFIG=str(root / "config"), DOCKER_HOST="unix:///unused"
        )
        policy = root / "policy"
        policy.write_text(
            json.dumps({"listen": f"{BRIDGE}:{PORT}", "agentGatewayRoute": "tools", "routes": {}})
        )
        policy.chmod(0o600)
        with (root / "server.log").open("wb") as log:
            server = subprocess.Popen(
                [
                    args.pair.resolve() / "litek8s",
                    "apiserver",
                    "--listen=127.0.0.1:6443",
                    "--runtime=crun",
                    "--node-dir",
                    root / "node",
                    "--data-dir",
                    root / "api",
                    "--kubeconfig",
                    root / "config",
                    "--authorization-mode=RBAC",
                ],
                stdout=log,
                stderr=log,
                env=dict(os.environ, LITEK8S_EGRESS_CONFIG=str(policy)) if shared else os.environ,
            )
        done, readings, windows = threading.Event(), [], []
        try:
            with ThreadPoolExecutor(max_workers=1) as pool:
                measurement = pool.submit(measure, server.pid, done, readings, 0.2)
                try:
                    exercise(root, args, server, shared, windows)
                finally:
                    done.set()
                measurement.result()
        finally:
            try:
                if server.poll() is None and (root / "config").exists():
                    run(
                        "kubectl",
                        "--kubeconfig",
                        root / "config",
                        "--cache-dir",
                        root / "cache",
                        "-n",
                        "demo",
                        "delete",
                        "job",
                        ACCOUNT,
                        "--ignore-not-found",
                        "--cascade=foreground",
                        "--timeout=25s",
                    )
                    for _ in range(100):
                        if not any(Path("/run/netns").glob("litek8s-*")):
                            break
                        time.sleep(0.1)
                    else:
                        raise RuntimeError("Job namespace not released")
            finally:
                server.terminate()
                server.wait(timeout=20)
        require(max(len(row["monitors"]) for row in readings) == 1, "expected exactly one monitor")
        ((start, end),) = windows
        idle = [r for r in readings if start <= r["monotonic_ns"] <= end]
        require(
            idle[-1]["monotonic_ns"] - idle[0]["monotonic_ns"] >= 60_000_000_000
            and all(len(row["monitors"]) == 1 for row in idle),
            "incomplete Job window",
        )
        return idle, [r for r in readings if r["monotonic_ns"] > end]


if __name__ == "__main__":
    if sys.argv[1:] == ["--tools"]:
        mcp()
    elif sys.argv[1:] in (["--client"], ["--revoked"], ["--hold"], ["--rotated"]):
        client()
    else:
        main()
