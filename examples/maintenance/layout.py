"""Owner-approved running totals in a private local example. No release or mail authority."""

import argparse
import fcntl
import hashlib
import json
import os
import sys
import tempfile
import time
from pathlib import Path

from preview import preview

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "platform/tools"))
from reviewed import signed


def proposal(raw, issue, policy, issued):
    state = json.loads(raw)
    result = preview(issue, issued)
    change = result["cases"][1]
    if (
        state["namespaceUid"] != policy["namespaceUid"]
        or state["app"] != policy["app"]
        or state["release"] != policy["release"]
        or state["runningTotal"] is not False
        or not policy["owner"]
        or type(state["generation"]) is not int
    ):
        raise ValueError("wrong application or setting")
    return {
        "case": change["id"],
        "action": "report.layout",
        "argument": change["setting"],
        "namespaceUid": policy["namespaceUid"],
        "app": policy["app"],
        "release": policy["release"],
        "source": result["sourceSha256"],
        "policy": policy["version"],
        "owner": policy["owner"],
        "baseSha256": hashlib.sha256(raw).hexdigest(),
        "issued": issued,
        "expires": result["expiresAt"],
        "previewSha256": hashlib.sha256(
            json.dumps(result["outputs"]["layoutOnly"], sort_keys=True).encode()
        ).hexdigest(),
    }


def apply(directory, issue, grant, signature, clock=time.time):
    # Only the operator writes the policy and allowed signers. Serialize decisions
    # and keep the receipt and new value in a single atomic replacement.
    with (directory / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        policy = json.loads((directory / "policy.json").read_bytes())
        decision = signed(grant, signature, directory / "owners", policy["owner"], "layout")
        target = directory / "settings.json"
        raw = target.read_bytes()
        issued = decision["issued"]
        if type(issued) is not int or decision != proposal(raw, issue, policy, issued):
            raise ValueError("approval does not match the current layout preview")
        now = clock()
        receipt = hashlib.sha256(json.dumps(decision, sort_keys=True).encode()).hexdigest()
        if not issued <= now < decision["expires"] or receipt in policy["revoked"]:
            raise ValueError("expired or revoked decision")
        state = json.loads(raw)
        state.update(
            runningTotal=True,
            generation=state["generation"] + 1,
            layoutReceipt={"at": now, "approval": receipt, "case": decision["case"], "by": policy["owner"]},
        )
        with tempfile.TemporaryDirectory(dir=directory) as scratch:
            tmp = Path(scratch) / "settings"
            with tmp.open("x") as stream:
                os.fchmod(stream.fileno(), 0o600)
                json.dump(state, stream, indent=2)
                stream.flush()
                os.fsync(stream.fileno())
            tmp.replace(target)
        fd = os.open(directory, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    return state["layoutReceipt"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("issue", type=Path)
    parser.add_argument("grant", type=Path)
    parser.add_argument("--signature", type=Path)
    args = parser.parse_args()
    issue = json.loads(args.issue.read_bytes())
    if args.signature:
        print(json.dumps(apply(args.directory, issue, args.grant, args.signature)))
        return
    policy = json.loads((args.directory / "policy.json").read_bytes())
    grant = proposal((args.directory / "settings.json").read_bytes(), issue, policy, int(time.time()))
    print(json.dumps(preview(issue, grant["issued"])["outputs"]["layoutOnly"], indent=2))
    print(json.dumps(grant, indent=2))
    if input("Request owner signature for this layout only? Type yes to save the proposal. ") != "yes":
        raise SystemExit("declined")
    with args.grant.open("x") as out:
        json.dump(grant, out, indent=2)


if __name__ == "__main__":
    main()
