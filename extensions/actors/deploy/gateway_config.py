"""One TLS and identity policy for the installed Pod and loopback tests."""
import copy
import json
from pathlib import Path

SERVICE = "agentgateway.actors-system.svc:9443"
HOST = "actors-gateway.actors-system.svc"
BACKEND = HOST + ":19444"
ISSUER = "https://kubernetes.default.svc.cluster.local"
AUDIENCE = "litek8s.dev/agentgateway"
PATH = "/v1alpha1/operations"


def pod_listener(site, root):
    placement = site["placement"]
    return listener_config(lambda name: str(Path(root) / name), "0.0.0.0", 9443, BACKEND, HOST,
                           placement["route"], placement["namespace"], site.get("executionMcp", False))


def listener_config(key, ip, port, backend, hostname, route, namespace, execution_mcp):
    tls = {"cert": key("listener.pem"), "key": key("listener.key"), "minTLSVersion": "TLS_V1_3"}
    mtls = {"cert": key("agentgateway.pem"), "key": key("agentgateway.key"),
            "root": key("signer-ca.pem"), "hostname": hostname, "alpn": ["http/1.1"]}
    claims = (
        f'jwt.aud == ["{AUDIENCE}"] && jwt["kubernetes.io"].namespace == "{namespace}" && '
        f'jwt["litek8s.dev"].route == "{route}" && '
        f'jwt.sub == "system:serviceaccount:{namespace}:agent-" + jwt["litek8s.dev"].attempt && '
        'jwt["kubernetes.io"].serviceaccount.name == "agent-" + jwt["litek8s.dev"].attempt && '
        'jwt["kubernetes.io"].serviceaccount.uid != "" && jwt["kubernetes.io"].pod.uid != "" && '
        'jwt["litek8s.dev"].jobUid != "" && jwt["litek8s.dev"].run != "" && '
        'request.headers["content-type"] == "application/json"'
    )
    policies = {
        "jwtAuth": {"mode": "strict", "issuer": ISSUER, "audiences": [AUDIENCE],
                    "jwks": {"file": key("cluster-jwks.json")}, "preserveToken": True},
        "authorization": {"rules": [claims]},
        "localRateLimit": [{"maxTokens": 64, "tokensPerFill": 32, "fillInterval": "1s"}],
        "buffer": {"request": {"maxBytes": 65536, "failureMode": "failClosed"}},
        "transformations": {"request": {
            "replace": '{"content-type":"application/json","authorization": request.headers["authorization"]}',
            "set": {":authority": json.dumps(backend)}}},
    }
    config = {
        "config": {"adminAddr": "off", "statsAddr": "off", "readinessAddr": "off", "workerThreads": 1},
        "gateways": {"actors": {"port": port, "bindAddress": ip, "protocol": "HTTPS", "tls": tls}},
        "routes": [{"name": route, "gateways": ["actors"],
                    "matches": [{"path": {"exact": PATH}, "method": "POST"}],
                    "policies": policies, "backends": [{"host": backend, "policies": {"backendTLS": mtls}}]}],
    }

    if execution_mcp:
        tool = copy.deepcopy(config["routes"][0])
        tool["name"] = "actors-mcp" if route != "actors-mcp" else "actors-tools"
        tool["matches"][0]["path"]["exact"] = "/v1alpha1/mcp"
        # This private profile is used only by explicitly configured Job clients.
        # A browser Origin, session ID or unsupported revision is never forwarded.
        rule = (claims + ' && !("origin" in request.headers) && !("mcp-session-id" in request.headers)'
                ' && request.headers["mcp-protocol-version"] in ["2025-06-18","2026-07-28"]'
                ' && request.headers["accept"].contains("application/json")'
                ' && request.headers["accept"].contains("text/event-stream")')
        tool["policies"]["authorization"]["rules"] = [rule]
        base = ('{"content-type":"application/json","authorization":request.headers["authorization"],'
                '"accept":"application/json, text/event-stream",'
                '"mcp-protocol-version":request.headers["mcp-protocol-version"]')
        method = base + ',"mcp-method":request.headers["mcp-method"]'
        tool["policies"]["transformations"]["request"]["replace"] = (
            '"mcp-name" in request.headers ? ' + method + ',"mcp-name":request.headers["mcp-name"]} : '
            '("mcp-method" in request.headers ? ' + method + '} : ' + base + '})')
        config["routes"].append(tool)
    return config
