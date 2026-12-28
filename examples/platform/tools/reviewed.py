"""Offline verification of a forge delivery, build evidence and a release decision.

The receiver supplies raw push bytes and a signature header. An operator owns
the policy, secret and OpenSSH allowed-signers files outside the checkout.
This renders a proposal only. It cannot push to a forge or deploy.
"""

import argparse
import hashlib
import hmac
import json
import subprocess
import time
from pathlib import Path

from promote import proposal


def signed(path, signature, signers, identity, scope):
    """Parse only the bytes that passed verification in this role's SSH namespace."""
    data = path.read_bytes()
    if not data or len(data) > 1024 * 1024 or not identity:
        raise ValueError("invalid signed record")
    result = subprocess.run(
        ["ssh-keygen", "-Y", "verify", "-f", signers, "-I", identity, "-n", "litek8s-" + scope, "-s", signature],
        input=data,
        timeout=10,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    if result.returncode:
        raise ValueError("untrusted " + scope)
    return json.loads(data)


def reviewed(policy, inbox, raw, signature, now):
    cfg = json.loads((policy / "target.json").read_bytes())
    secret = (policy / "webhook.key").read_bytes()
    if (
        len(secret) < 32
        or len(raw) > 2**20
        or not hmac.compare_digest(signature, "sha256=" + hmac.digest(secret, raw, "sha256").hex())
    ):
        raise ValueError("invalid push signature")
    event = json.loads(raw)
    if (
        event["repository"]["full_name"] != cfg["repository"]
        or event["ref"] != cfg["ref"]
        or event.get("deleted")
        or event.get("forced")
        or not cfg["ref"].startswith("refs/heads/")
    ):
        raise ValueError("unexpected push")
    build = signed(inbox / "build.json", inbox / "build.sig", policy / "builders", cfg["builder"], "build")
    grant = signed(inbox / "release.json", inbox / "release.sig", policy / "reviewers", cfg["reviewer"], "release")
    if (
        build["source"] != event["after"]
        or build["pushSha256"] != hashlib.sha256(raw).hexdigest()
        or build["repository"] != cfg["repository"]
        or grant["policy"] != cfg["policy"]
        or grant["namespaceUid"] != cfg["namespaceUid"]
        or grant["expires"] - grant["issued"] > 3600
        or grant["buildSha256"] != hashlib.sha256(json.dumps(build, sort_keys=True).encode()).hexdigest()
    ):
        raise ValueError("changed push, policy, build or deployment identity")
    return proposal((policy / "deployment.json").read_bytes(), cfg["target"], build, grant, now)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("policy", "inbox", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    result = reviewed(
        args.policy,
        args.inbox,
        (args.inbox / "push.json").read_bytes(),
        (args.inbox / "push.signature").read_text().strip(),
        time.time(),
    )
    with args.output.open("xb") as stream:
        stream.write(result)
