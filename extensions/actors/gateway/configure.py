#!/usr/bin/env python3
"""Produce the dedicated Agentgateway listener for a reviewed bridge plan."""
import argparse
import copy
import hashlib
import ipaddress
import json
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "deploy"))
from render import render, require, unique

VERSION = "1.8.1"
REVISION = "b22a72a024a29699b559ea8df2deb32c7bcb4ccf"
ISSUER = "https://kubernetes.default.svc.cluster.local"
AUDIENCE = "litek8s.dev/agentgateway"
PATH = "/v1alpha1/operations"


def listener(root, ip, port, signer, route, namespace, *, execution_mcp=False):
    """One dedicated address and one route. The CLI obtains them from render()."""
    require(ipaddress.IPv4Address(ip).is_private and not ipaddress.ip_address(ip).is_unspecified,
            "expected a private IPv4 address")
    require(1024 <= signer <= 65535 and signer != port, "invalid signer port")
    require(re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", route) and namespace == "actors-jobs", "invalid route")
    def key(name):
        return str((root / name).resolve(strict=True))
    tls = {"cert": key("listener.pem"), "key": key("listener.key"), "minTLSVersion": "TLS_V1_3"}
    backend = f"127.0.0.1:{signer}"
    mtls = {"cert": key("agentgateway.pem"), "key": key("agentgateway.key"),
            "root": key("signer-ca.pem"), "hostname": "localhost", "alpn": ["http/1.1"]}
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


def verify(binary, digest):
    require(re.fullmatch("[0-9a-f]{64}", digest) and hashlib.sha256(binary.read_bytes()).hexdigest() == digest,
            "unexpected Agentgateway binary")
    version = json.loads(subprocess.check_output([binary, "--version"], timeout=10))
    require(version["version"] == VERSION and version["git_revision"] == REVISION, "unqualified gateway version")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, type=Path)
    parser.add_argument("--keys", required=True, type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--signer-port", type=int, default=19444)
    parser.add_argument("--execution-mcp", action="store_true")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    verify(binary, args.sha256)
    site = json.loads(args.site.read_bytes(), object_pairs_hook=unique)
    plan = render(site, "bridge")
    require(not plan["operatorRestartRequired"], "confirm the installed bridge before configuring a route")
    render(site, "trusted-http")
    placement = plan["signerConfig"]["placement"]
    ip, port = placement["bridge"].split(":")
    result = listener(args.keys, ip, int(port), args.signer_port, placement["route"], placement["namespace"],
                      execution_mcp=args.execution_mcp)
    encoded = json.dumps(result, indent=2)
    subprocess.run([binary, "-c", encoded, "--validate-only"], check=True, timeout=20,
                   stdout=subprocess.DEVNULL)
    print(encoded)


if __name__ == "__main__":
    main()
