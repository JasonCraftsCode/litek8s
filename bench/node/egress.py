#!/usr/bin/env python3
"""End-to-end restricted networking test. Run as root only inside a fresh small-host guest."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time

IMAGE = "docker.io/library/busybox@sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05"
BRIDGE = "10.42.0.1"
SERVICE = "kubernetes.default.svc.cluster.local"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def run(*args, data=None):
    result = subprocess.run(args, text=True, input=data, capture_output=True, timeout=60)
    require(result.returncode == 0, result.stderr)
    return result.stdout


def pod():
    return {"apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "client", "namespace": "demo", "annotations": {"litek8s.dev/egress-route": "inventory"}},
            "spec": {"serviceAccountName": "reader", "automountServiceAccountToken": False,
                     "dnsPolicy": "ClusterFirst", "securityContext": {"runAsUser": 65532, "runAsGroup": 65532},
                     "terminationGracePeriodSeconds": 1,
                     "containers": [{"name": "client", "image": IMAGE, "imagePullPolicy": "Never", "command": ["sleep", "600"],
                                     "volumeMounts": [{"name": "gateway", "mountPath": "/run/egress", "readOnly": True}],
                                     "resources": {"limits": {"memory": "32Mi"}}}],
                     "volumes": [{"name": "gateway", "projected": {"sources": [
                         {"serviceAccountToken": {"audience": "litek8s.dev/egress", "expirationSeconds": 600, "path": "token"}},
                         {"configMap": {"name": "kube-root-ca.crt", "items": [{"key": "ca.crt", "path": "ca.crt"}]}}
                     ]}}]}}


def probe():
    """Use the client network namespace, with code and projected files supplied by the fixture."""
    import http.client
    import ssl
    import struct

    action, value, token, ca = json.load(sys.stdin)
    if action == "gateway":
        conn = http.client.HTTPSConnection(BRIDGE, 8443, timeout=4, context=ssl.create_default_context(cadata=ca))
        conn.request("GET", "/v1/inventory", headers={"Authorization": "Bearer " + token, "Cookie": "not-for-upstream"})
        reply = conn.getresponse()
        require(reply.status == value, f"expected gateway HTTP {value}, got {reply.status}")
        if value == 200:
            require(reply.read() == b"accepted", "bad backend response")
        else:
            require(b"partial" not in reply.read(), "revoked response escaped the gateway")
        conn.close()
    elif action == "udp-send":
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.sendto(b"restricted", (BRIDGE, value))
    elif action == "blocked":
        try:
            host, port = value if isinstance(value, list) else (BRIDGE, value)
            socket.create_connection((host, port), timeout=0.6).close()
        except TimeoutError:
            return
        raise RuntimeError(f"direct TCP port {value} allowed")
    else:
        name, ip = value
        query = struct.pack("!HHHHHH", 123, 256, 1, 0, 0, 0)
        query += b"".join(bytes([len(label)]) + label.encode() for label in name.split(".")) + b"\0\0\1\0\1"
        if action == "udp":
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.settimeout(3)
                s.connect((BRIDGE, 53))
                s.send(query)
                reply = s.recv(4096)
        else:
            with socket.create_connection((BRIDGE, 53), timeout=3) as s:
                s.sendall(len(query).to_bytes(2) + query)
                with s.makefile("rb") as stream:
                    reply = stream.read(int.from_bytes(stream.read(2)))
        require(reply[:2] == query[:2] and reply[3] == (0 if ip else 3), f"bad {action} response for {name}")
        require(int.from_bytes(reply[6:8]) == int(bool(ip)), f"wrong answer count for {name}")
        if ip:
            require(reply.endswith(socket.inet_aton(ip)), "unexpected service address")


def main():
    global IMAGE
    evidence = Path("revocation.json") if sys.argv[4:] == ["--evidence"] else None
    require((len(sys.argv) == 4 or evidence is not None) and sys.argv[1] == "--disposable-vm" and os.getuid() == 0,
            "usage: sudo python3 egress.py --disposable-vm /path/to/binary-pair /path/to/resource-images.tar.gz")
    binary = Path(sys.argv[2]).resolve() / "litek8s"
    require(binary.is_file() and binary.with_name("litek8s-shim").is_file(), "missing release pair")
    require(not any(Path("/run/netns").glob("litek8s-*")) and "lkeg_" not in run("nft", "list", "tables"),
            "expected an empty disposable guest")
    with open(sys.argv[3], "rb") as cache:
        digest = hashlib.file_digest(cache, "sha256").hexdigest()
    cache = {
        "aarch64": "22b4eae1be55907aa238863921e0294aef130c79014901c3f95dd8d358eabe37",
        "x86_64": "5e29458e50f6795993fcb77249659ec25f7d35dba4c417815370f29f5d721737",
    }[os.uname().machine]
    require(digest == cache, "unexpected image cache")
    if os.uname().machine == "x86_64":
        from probe import busybox_image
        IMAGE = busybox_image(os.uname().machine)
    os.environ.pop("KUBECONFIG", None)
    os.environ.pop("DOCKER_HOST", None)
    base = Path("/var/lib/litek8s")
    base.mkdir(exist_ok=True)
    root = Path(tempfile.mkdtemp(dir=base, prefix="egress-"))
    os.environ["LITEK8S_HOME"] = str(root / "home")
    print(root)
    images = root / "n/crun/images"
    images.mkdir(parents=True)
    run("tar", "-xf", sys.argv[3], "-C", images)
    config = root / "k"
    policy = root / "policy"

    def grant(routes):
        tmp = root / "new"
        tmp.touch(mode=0o600)
        tmp.write_text(json.dumps({"listen": f"{BRIDGE}:8443", "routes": routes}))
        tmp.replace(policy)

    def k(*args, data=None):
        return run("kubectl", "--kubeconfig", config, "--cache-dir", root / "cache",
                   "--server=https://127.0.0.1:6443", *args, data=data)

    def obj(*args):
        return json.loads(k("get", *args, "-o", "json"))

    def start():
        with (root / "server.log").open("ab") as log:
            return subprocess.Popen(
                [binary, "apiserver", "--listen", "127.0.0.1:6443", "--node-dir", root / "n",
                 "--data-dir", root / "a", "--kubeconfig", config, "--runtime", "crun",
                 "--authorization-mode", "RBAC", "--tls-san", BRIDGE],
                stdout=log, stderr=log, env=dict(os.environ, LITEK8S_EGRESS_CONFIG=str(policy)))

    def ready():
        for _ in range(100):
            require(process.poll() is None, "agent failed")
            if config.is_file():
                try:
                    if k("get", "--raw=/readyz").strip() == "ok":
                        break
                except RuntimeError:
                    pass
            time.sleep(0.3)
        else:
            raise RuntimeError("agent not ready")
        require(k("config", "current-context").strip(), "missing fixture context")
        require(BRIDGE in run("ip", "-4", "addr", "show", "litek8s0"), "missing bundled bridge")
        require(Path("/sys/class/net/litek8s0/address").read_text().strip() == "02:42:0a:2a:00:01", "unstable bridge MAC")

    grant({})
    # Model a crash after releasing the sandbox but before releasing its
    # firewall. Both tables must disappear while new guards survive.
    stale = "lkeg_" + secrets.token_hex(12)
    run("nft", "-f", "-", data=f"add table ip {stale}\nadd table netdev {stale}\n")
    process = start()
    try:
        ready()
        k("create", "namespace", "demo")
        k("label", "namespace", "demo", "litek8s.dev/isolation=untrusted")
        k("-n", "demo", "create", "serviceaccount", "reader")
        k("-n", "demo", "create", "serviceaccount", "other")
        other = k("-n", "demo", "create", "token", "other", "--audience=litek8s.dev/egress", "--duration=10m").strip()
        require(other, "missing second identity")
        policy_object = {"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy",
                         "metadata": {"name": "client", "namespace": "demo"},
                         "spec": {"podSelector": {}, "policyTypes": ["Egress"], "egress": [{}]}}
        k("create", "-f", "-", data=json.dumps(policy_object))
        k("create", "-f", "-", data=json.dumps(pod()))
        try:
            k("-n", "demo", "wait", "--for=condition=Ready", "pod/client", "--timeout=25s")
        except RuntimeError:
            print(k("-n", "demo", "describe", "pod", "client"))
            raise
        tables = run("nft", "list", "tables")
        require(stale not in tables, "agent kept orphaned tables")
        require("table netdev lkeg_" in tables and "table ip lkeg_" in tables, "missing sandbox enforcement")
        resolver = k("-n", "demo", "exec", "client", "--", "cat", "/etc/resolv.conf")
        require([s for s in resolver.splitlines() if s.startswith("nameserver")] == [f"nameserver {BRIDGE}"],
                "unexpected DNS servers")
        netns, = Path("/run/netns").glob("litek8s-*")
        token = k("-n", "demo", "exec", "client", "--", "cat", "/run/egress/token").strip()
        ca = k("-n", "demo", "exec", "client", "--", "cat", "/run/egress/ca.crt")
        require(token and ca, "missing projection")
        backend = secrets.token_hex(32)
        seen = []
        pending, disconnected = threading.Event(), threading.Event()

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                seen.append(self.path == "/items" and self.headers.get("Authorization") == f"Bearer {backend}"
                            and "Cookie" not in self.headers)
                self.send_response(200)
                if len(seen) == 3:
                    # Keep the body incomplete until the proxy hangs up.
                    self.send_header("Content-Length", "1024")
                    self.end_headers()
                    self.wfile.write(b"partial")
                    self.connection.settimeout(5)
                    pending.set()
                    try:
                        if not self.connection.recv(1):
                            disconnected.set()
                    except ConnectionResetError:
                        disconnected.set()
                    return
                self.end_headers()
                self.wfile.write(b"accepted")

        def check(action, expected, bearer=token):
            print("testing", action, expected)
            run("nsenter", f"--net={netns}", "--", sys.executable, __file__, "--probe",
                data=json.dumps([action, expected, bearer, ca]))

        def uid(*args):
            return obj(*args)["metadata"]["uid"]

        service_ip = obj("-n", "default", "service", "kubernetes")["spec"]["clusterIP"]
        with http.server.HTTPServer(("127.0.0.1", 0), Handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            route = {"clusterUid": uid("namespace", "kube-system"), "namespace": "demo", "namespaceUid": uid("namespace", "demo"),
                     "serviceAccount": "reader", "serviceAccountUid": uid("-n", "demo", "serviceaccount", "reader"),
                     "pod": "client", "podUid": uid("-n", "demo", "pod", "client"), "principal": "fixture",
                     "expires": int(time.time()) + 600, "dns": [SERVICE], "upstream": f"127.0.0.1:{server.server_port}",
                     "path": "/items", "bearer": backend, "requestsPerMinute": 1, "tokensPerMinute": 0, "concurrency": 1}
            check("gateway", 403)
            check("udp", [SERVICE, None])
            grant({"inventory": dict(route, podUid="stale")})
            check("gateway", 403)
            grant({"inventory": route})
            check("gateway", 403, "invalid")
            check("gateway", 403, other)
            check("gateway", 200)
            check("gateway", 429)
            for proto in ["udp", "tcp"]:
                check(proto, [SERVICE, service_ip])
                check(proto, ["example.invalid", None])
            check("blocked", 1053)
            check("blocked", [service_ip, 443])
            require(not run("nsenter", f"--net={netns}", "--", "ip", "-6", "route", "show", "default").strip(),
                    "unexpected IPv6 route")
            # Stub a metadata endpoint locally. No real metadata service
            # or network outside the disposable VM is contacted.
            metadata = "169.254.169.254"
            run("ip", "address", "add", f"{metadata}/32", "dev", "lo")
            try:
                with socket.create_server((metadata, 80)):
                    check("blocked", [metadata, 80])
            finally:
                run("ip", "address", "del", f"{metadata}/32", "dev", "lo")
            with socket.create_server((BRIDGE, 31022)) as control:
                port = control.getsockname()[1]
                socket.create_connection((BRIDGE, port), timeout=1).close()
                check("blocked", port)
                process.kill()
                process.wait(timeout=10)
                check("blocked", port)
                process = start()
                ready()
                k("-n", "demo", "wait", "--for=condition=Ready", "pod/client", "--timeout=25s")
                require(netns.exists() and "table netdev lkeg_" in run("nft", "list", "tables"), "lost live guard on restart")
                check("blocked", port)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sink:
                sink.bind((BRIDGE, 0))
                sink.settimeout(0.5)
                check("udp-send", sink.getsockname()[1])
                try:
                    sink.recv(32)
                except TimeoutError:
                    pass
                else:
                    raise RuntimeError("direct UDP allowed")
            original = backend
            backend = secrets.token_hex(32)
            grant({"inventory": dict(route, bearer=backend)})
            check("gateway", 200)
            readings = []
            with ThreadPoolExecutor(max_workers=2) as pool:
                done = threading.Event()
                if evidence:
                    from agent_runs import measure
                    monitor = pool.submit(measure, process.pid, done, readings)
                try:
                    grant({"inventory": dict(route, bearer=backend, requestsPerMinute=4)})
                    active = pool.submit(check, "gateway", 403)
                    require(pending.wait(3), "no open upstream response")
                    check("gateway", 429)
                    require(not disconnected.is_set() and not active.done(), "request ended before withdrawal")
                    revoked = time.monotonic()
                    grant({})
                    require(disconnected.wait(2), "proxy retained a revoked upstream")
                    elapsed = time.monotonic() - revoked
                    active.result(timeout=2)
                finally:
                    done.set()
                    if evidence:
                        monitor.result(timeout=2)
            check("gateway", 403)
            # Reauthorization must release the previous concurrency slot.
            grant({"inventory": dict(route, bearer=backend, requestsPerMinute=4)})
            check("gateway", 200)
            grant({})
            check("gateway", 403)
            check("udp", [SERVICE, None])
            k("-n", "demo", "patch", "networkpolicy", "client", "--type=merge", "-p", '{"spec":{"egress":[]}}')
            for _ in range(50):
                if "--dport 8443" not in run("iptables-save", "-t", "mangle"):
                    break
                time.sleep(0.2)
            check("blocked", 8443)
            require(seen == [True] * 4, "unexpected upstream requests or credentials")
            server.shutdown()
        workload = k("-n", "demo", "exec", "client", "--", "env") + k("-n", "demo", "logs", "client")
        require(not any(secret in workload for secret in [original, backend]), "backend secret reached workload")
        k("-n", "demo", "delete", "pod", "client", "--timeout=30s")
        for _ in range(50):
            if "lkeg_" not in run("nft", "list", "tables"):
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("sandbox tables leaked")
        logs = (root / "server.log").read_text()
        require(not any(secret in logs for secret in [token, other, original, backend]), "credential in logs")
        if evidence:
            require(len(readings) > 2 and all(len(r["monitors"]) == 1 for r in readings), "missing revocation samples")
            with evidence.open("x") as output:
                json.dump(dict(binary=hashlib.sha256(binary.read_bytes()).hexdigest(), closed_s=elapsed,
                               authenticated_calls=len(seen), ticks=os.sysconf("SC_CLK_TCK"), samples=readings), output)
        print("restricted egress passed")

    except Exception:
        print("see", root / "server.log")
        raise
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=20)


if __name__ == "__main__":
    if sys.argv[1:] == ["--probe"]:
        probe()
    else:
        main()
