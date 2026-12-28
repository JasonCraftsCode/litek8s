"""Drive one verified phase using a manager-owned, idempotent host adapter."""

import argparse
import hashlib
import json
import subprocess
import time
from pathlib import Path

from checkpoint import fresh, observe, record, require


def revision(state):
    """Optimistic concurrency token, independent of JSON key order or wall clock precision."""
    return hashlib.sha256(json.dumps(state, sort_keys=True, allow_nan=False).encode()).hexdigest()


def owned(current, operation, generation):
    require(
        current and (current["operationId"], current["generation"]) == (operation, generation),
        "missing checkpoint or different owner",
    )
    return current


def status(directory, machine, operation, generation):
    state = record(directory, machine, lambda current: owned(current, operation, generation))
    return {"revision": revision(state), "state": state}


def advance(directory, machine, operation, generation, adapter, now=time.time, *, expected=None, authorize=None):
    """Journal the intent before dispatch. After interruption only query its outcome.

    The adapter must fence each action by ID and recheck host and leader preconditions.
    Only an authoritative NotApplied response can release a pending action for retry.
    """
    created = False

    def prepare(current):
        nonlocal created
        owned(current, operation, generation)
        require(expected is None or revision(current) == expected, "checkpoint changed, read status again")
        if authorize is not None:
            authorize(current)
        else:
            require("authority" not in current, "a signed site command is required")
        if current["phase"] == "Complete" or "intent" in current:
            return current
        # Don't initiate a new write from stale inventory or a stale transition.
        dispatched = now()
        require(0 <= dispatched - current["updated"] <= 120, "reconcile stale progress first")
        identity = [
            machine,
            operation,
            generation,
            current["phase"],
            current["source"],
            current["sourceUid"],
            current["target"],
        ]
        key = hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        created = True
        # Even a fresh observation can predate dispatch. Neither success nor
        # absence can be certified by an earlier inventory sample.
        # A fenced retry can occur in the same clock tick. Keep the idempotency
        # key stable but never make a past manager revision current again.
        return dict(current, intent=key, updated=dispatched, dispatch=current.get("dispatch", 0) + 1)

    state = record(directory, machine, prepare)
    if state["phase"] == "Complete":
        return state
    reply = adapter("Apply" if created else "Inspect", state)
    require(reply["intent"] == state["intent"], "unrelated action")
    result = reply["result"]
    if result == "Unknown":
        return state

    def commit(current):
        require(current == state, "machine advanced during adapter call")
        updated = dict(current)
        del updated["intent"]
        if result == "NotApplied" and not created:
            fresh(reply, now())
            require(
                reply["confirmedAt"] >= state["updated"] and reply["fenced"] is True,
                "the previous action could still run",
            )
            return dict(updated, updated=reply["confirmedAt"])
        require(result == "Observed", "reconcile an unverified adapter reply")
        verified = observe(updated, reply["event"], now())
        require(verified["phase"] != current["phase"], "missing new transition")
        return verified

    return record(directory, machine, commit)


def operator_adapter(path):
    require(path.is_absolute() and path.is_file(), "use an absolute operator-owned adapter path")

    def call(action, state):
        command = json.dumps({"action": action, "state": state}).encode()
        output = subprocess.run(
            [path],
            input=command,
            check=True,
            timeout=120,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        ).stdout
        return json.loads(output)

    return call


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path)
    cli.add_argument("machine")
    cli.add_argument("operation")
    cli.add_argument("generation", type=int)
    action = cli.add_mutually_exclusive_group(required=True)
    action.add_argument(
        "--status", action="store_true", help="read a checkpoint without contacting the adapter"
    )
    action.add_argument("--adapter", type=Path)
    cli.add_argument("--expect", help="only dispatch against this revision from --status")
    args = cli.parse_args()
    if args.status:
        if args.expect is not None:
            cli.error("--expect requires --adapter")
        print(json.dumps(status(args.directory, args.machine, args.operation, args.generation), indent=2))
        return
    state = advance(
        args.directory, args.machine, args.operation, args.generation,
        operator_adapter(args.adapter), expected=args.expect,
    )
    print(json.dumps(state, indent=2))


if __name__ == "__main__":
    main()
