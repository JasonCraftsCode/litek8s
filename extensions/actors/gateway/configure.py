#!/usr/bin/env python3
"""Produce the dedicated Agentgateway listener for a reviewed bridge plan."""
import argparse
import hashlib
import ipaddress
import json
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "deploy"))
from gateway_config import listener_config, pod_listener
from render import TLS, render, require, unique

VERSION = "1.8.1"
REVISION = "b22a72a024a29699b559ea8df2deb32c7bcb4ccf"


def listener(root, ip, port, signer, route, namespace, *, execution_mcp=False):
    """Exercise the same listener policy with ephemeral loopback test ports."""
    require(ipaddress.IPv4Address(ip).is_private and not ipaddress.ip_address(ip).is_unspecified,
            "expected a private IPv4 address")
    require(1024 <= signer <= 65535 and signer != port, "invalid signer port")
    require(re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", route) and namespace == "actors-jobs", "invalid route")
    def key(name):
        return str((root / name).resolve(strict=True))
    return listener_config(key, ip, port, f"127.0.0.1:{signer}", "localhost", route, namespace, execution_mcp)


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
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    verify(binary, args.sha256)
    site = json.loads(args.site.read_bytes(), object_pairs_hook=unique)
    plan = render(site, "bridge")
    require(not plan["operatorRestartRequired"], "confirm the installed bridge before configuring a route")
    render(site, "trusted-http")
    # Validate against the operator's local key directory. The deployed
    # configuration always uses the read-only Secret mount instead.
    encoded = json.dumps(pod_listener(site, args.keys.resolve(strict=True)))
    subprocess.run([binary, "-c", encoded, "--validate-only"], check=True, timeout=20,
                   stdout=subprocess.DEVNULL)
    print(json.dumps(pod_listener(site, TLS), indent=2))


if __name__ == "__main__":
    main()
