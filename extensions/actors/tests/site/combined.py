#!/usr/bin/env python3
"""Preflight the two-Pod credential layout with disposable keys and no cluster."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lifecycle import enable, jwks, manager, require


def check(binary, root):
    t = manager(binary, root)
    config, _ = enable(t)
    internal = [t.pins.pop(name) for name in ("gateway", "runner", "connector")]
    t.configure()
    t.enroll("proxy", "gateway", 56)
    gateway = t.pins.pop("proxy")
    gateway.pop("verifiedAt")
    gateway["subject"] = "service/agentgateway"
    authority = "actors-gateway.actors-system.svc"
    bridge = dict(purpose="bridge", listen="0.0.0.0:19444", allowedHosts=[authority], allowedOrigins=[],
                  clientCa="ca.pem", serverCert="server.pem", serverKey="server.key", identities=[gateway])
    (root / "bridge.json").write_text(json.dumps(bridge))

    def peer(name, serial):
        t.certificate(name, serial, "clientAuth")
        identity = name + "-client.pem"
        (root / identity).write_bytes((root / (name + ".pem")).read_bytes() + (root / (name + ".key")).read_bytes())
        return dict(url="https://inventory.actors-inventory.svc:8443", ca="ca.pem", identity=identity)

    old_keys = config.pop("gatewayKeys")
    runtime = dict(tlsConfig="bridge.json", clusterKeys=jwks(t, "cluster"),
                   generation=1, inventory=peer("dispatch", 57),
                   reconciliation=peer("reconciliation", 58))
    config["execution"] = runtime
    site = root / "site.json"
    site.write_text(json.dumps(config))
    result = t.check(True)
    require(result["inProcessExecution"] and result["dispatch"], "expected combined execution")
    require(not list(root.glob("*.db*")), "preflight opened the journal")

    # No private key is required for HTTP. Only MCP requestState leaves the process.
    site.write_text(json.dumps(dict(config, gatewayKeys=old_keys)))
    t.check(False)
    mcp = dict(executionMcp=True, continuationKey="bridge-signer.key", continuationKeyId="mcp-1")
    site.write_text(json.dumps(dict(config, execution=dict(runtime, **mcp))))
    t.check(True)
    for invalid in [dict(generation=0), dict(signingKey="bridge-signer.key"), dict(keyId="bridge-signer"),
                    dict(executionMcp=True), dict(mcp, executionMcp=False), dict(mcp, continuationKeyId=""),
                    dict(mcp, continuationKey="site-signer.key"), dict(mcp, continuationKey="cluster.key"),
                    dict(reconciliation=runtime["inventory"]), dict(tlsConfig="tls.json"),
                    dict(reconciliation=dict(runtime["reconciliation"], url="https://other.test"))]:
        site.write_text(json.dumps(dict(config, execution=dict(runtime, **invalid))))
        t.check(False)
    site.write_text(json.dumps(dict(t.site, execution=runtime)))
    t.check(False)
    site.write_text(json.dumps(config))
    for pin in internal:
        t.pins["removed"] = pin
        t.configure()
        t.check(False)
    del t.pins["removed"]
    t.configure()
    for invalid in [dict(allowedHosts=[authority + ":19444"]), dict(allowedHosts=["other.test"]),
                    dict(allowedHosts=[authority, "other.test"]), dict(identities=internal),
                    dict(identities=[dict(gateway, tenant="another")])]:
        (root / "bridge.json").write_text(json.dumps(dict(bridge, **invalid)))
        t.check(False)
    (root / "bridge.json").write_text(json.dumps(bridge))
    t.check(True)
    require(not list(root.glob("*.db*")), "invalid configuration changed persistent state")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    with tempfile.TemporaryDirectory(prefix="actors-combined-") as tmp:
        check(parser.parse_args().binary.resolve(strict=True), Path(tmp))
    print("Combined execution preflight and credential rejection passed")
