"""Accept a manager's signed command at the site that owns the machine journal."""

import argparse
import fcntl
import hashlib
import json
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from checkpoint import record, require
from executor import advance, operator_adapter, owned, revision, status

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "platform/tools"))
from reviewed import signed


@contextmanager
def dispatch_lock(directory, machine):
    # Serializes a handoff with the entire adapter call, including the gap
    # between recording an intent and starting the host command.
    key = hashlib.sha256(machine.encode()).hexdigest()
    with (directory / (key + ".dispatch")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def assign(directory, machine, operation, generation, expected, fleet, site, manager):
    """Operator-only. Never clear a pending intent, even on a change of owner."""
    require(all(isinstance(v, str) and v.strip() for v in (fleet, site, manager)), "missing authority")

    def update(state):
        owned(state, operation, generation)
        require(revision(state) == expected, "checkpoint changed, read status again")
        require(state["phase"] != "Complete", "operation already complete")
        old = state.get("authority")
        if old:
            require((old["fleet"], old["site"]) == (fleet, site), "different fleet or site")
        authority = dict(fleet=fleet, site=site, manager=manager, epoch=old["epoch"] + 1 if old else 1)
        return dict(state, authority=authority)

    with dispatch_lock(directory, machine):
        return record(directory, machine, update)


def request(state, issued):
    require("authority" in state and state["phase"] != "Complete", "no active site assignment")
    return dict(
        authority=state["authority"],
        machineId=state["machineId"],
        nodeName=state["nodeName"],
        operationId=state["operationId"],
        generation=state["generation"],
        phase=state["phase"],
        source=state["source"],
        sourceUid=state["sourceUid"],
        target=state["target"],
        desiredOS=state["desiredOS"],
        originalBoot=state["originalBoot"],
        action="Inspect" if "intent" in state else "Apply",
        revision=revision(state),
        issued=issued,
        expires=issued + 120,
    )


def deliver(directory, machine, operation, generation, command, signature, adapter, now=time.time):
    def authorize(state):
        require("authority" in state, "no site assignment")
        manager = state["authority"]["manager"]
        grant = signed(command, signature, directory / "managers", manager, "fleet")
        issued = grant["issued"]
        require(type(issued) is int and grant == request(state, issued), "superseded or unrelated command")
        require(issued <= now() < grant["expires"], "expired or future command")

    with dispatch_lock(directory, machine):
        return advance(directory, machine, operation, generation, adapter, now, authorize=authorize)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="private site journal with a managers allowed-signers file")
    parser.add_argument("machine")
    parser.add_argument("operation")
    parser.add_argument("generation", type=int)
    actions = parser.add_subparsers(dest="action", required=True)
    owner = actions.add_parser("assign", help="local site operator only")
    owner.add_argument("fleet")
    owner.add_argument("site")
    owner.add_argument("manager")
    owner.add_argument("--expect", required=True)
    actions.add_parser("request", help="render one command for review and signature")
    apply = actions.add_parser("deliver", help="verify a signed command against current site state")
    apply.add_argument("command", type=Path)
    apply.add_argument("signature", type=Path)
    apply.add_argument("--adapter", required=True, type=Path)
    args = parser.parse_args()
    key = args.directory, args.machine, args.operation, args.generation
    if args.action == "assign":
        result = assign(*key, args.expect, args.fleet, args.site, args.manager)
    elif args.action == "request":
        result = request(status(*key)["state"], int(time.time()))
    else:
        result = deliver(*key, args.command, args.signature, operator_adapter(args.adapter))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
