"""Record verified fleet observations outside clusters. Adapters retain all write authority."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fresh(report, now):
    require(report["online"] is True and 0 <= now - report["confirmedAt"] <= 120,
            "reconcile offline or stale evidence")


def begin(plan, machine, now):
    fresh(machine, now)
    member = machine["membership"]
    source = None if member == "standalone" else member["clusterId"]
    node = None if not source else member["nodeUid"]
    target = plan["target"]
    maintenance = target == "maintenance"
    require(plan["operationId"] and type(plan["generation"]) is int and plan["generation"] > 0
            and type(machine["revision"]) is int and machine["revision"] >= 0
            and machine["machineId"] == plan["machineId"]
            and machine["revision"] == plan["inventoryRevision"] and plan["source"] == source
            and machine.get("activeOperation") in (None, plan["operationId"])
            and source != target, "plan does not match current inventory")
    expected = []
    if target and not maintenance:
        expected.append((target, "Join", None))
    if source:
        expected.append((source, "Maintenance" if maintenance else "Leave", node))
    require(len(expected) == len(plan["assessments"]), "incomplete preview")
    for (cluster, action, uid), reply in zip(expected, plan["assessments"]):
        body = dict(operationId=plan["operationId"], generation=plan["generation"], clusterId=cluster,
                    nodeName=machine["nodeName"], machineId=machine["machineId"], expectedNodeUid=uid,
                    action=action, role="worker")
        require(reply["preview"] is True and reply["decision"] == "Accept" and reply["request"] == body
                and reply["clusterId"] == cluster, "request a fresh accepted preview")
    require(plan["next"] != "Hold", "blocked operation")
    if maintenance:
        require(machine["bootId"] and machine["desiredOS"], "missing boot ID or desired OS")
    return {"machineId": machine["machineId"], "nodeName": machine["nodeName"], "source": source,
            "sourceUid": node, "target": target, "operationId": plan["operationId"],
            "generation": plan["generation"], "originalBoot": machine.get("bootId"),
            "desiredOS": machine.get("desiredOS"), "inventoryRevision": machine["revision"],
            "phase": "Drain" if source else ("Maintenance" if maintenance else "Admission"),
            "inventoryConfirmedAt": machine["confirmedAt"], "updated": now, "history": []}


def observe(state, event, now):
    require("intent" not in state, "reconcile the pending action through the executor")
    for key in ("operationId", "machineId", "generation", "nodeName"):
        require(event[key] == state[key], "unrelated operation or machine")
    fingerprint = hashlib.sha256(json.dumps(event, sort_keys=True).encode()).hexdigest()
    if any(old["id"] == fingerprint for old in state["history"]):
        return state
    fresh(event, now)
    phase = state["phase"]
    require(event["phase"] == phase and event["confirmedAt"] >= state["updated"],
            "unexpected phase or stale observation")
    source, uid, target = state["source"], state["sourceUid"], state["target"]
    if phase in ("Drain", "Release"):
        require(event["clusterId"] == source and event["nodeUid"] == uid and event["decision"] == "Accept",
                "source membership changed or cluster blocked the action")
    if phase == "Drain":
        require(all(event[k] is True for k in ("cordoned", "drained", "replacementsReady", "storageSafe")),
                "wait for cluster drain and replacement health")
        following = "Maintenance" if target == "maintenance" else "Release"
    elif phase == "Release":
        require(all(event[k] is True for k in ("agentStopped", "credentialsRevoked", "registrationRemoved",
                                              "routesRemoved", "volumesDetached", "dataIsolated")),
                "release has not been confirmed by the source and host")
        following = "Admission" if target else "Complete"
    elif phase == "Admission":
        require(event["clusterId"] == target and event["decision"] == "Accept"
                and event["standalone"] is True and event["action"] == "Join",
                "confirm standalone state and repeat destination assessment")
        following = "Enrollment"
    elif phase == "Enrollment":
        require(event["clusterId"] == target and event["nodeUid"] and event["nodeUid"] != uid
                and event["role"] == "worker" and all(event[k] is True for k in
                    ("ready", "runtimeReady", "networkReady", "policyReady")),
                "destination has not confirmed a fresh healthy worker")
        following = "Complete"
    elif phase == "Maintenance":
        require(event["clusterId"] == source and event["nodeUid"] == uid and event["windowApproved"] is True
                and event["bootId"] and event["bootId"] != state["originalBoot"]
                and event["os"] == state["desiredOS"] and event["healthy"] is True
                and (not source or event["cordonRestored"] is True), "OS or post-reboot checks pending")
        following = "Complete"
    else:
        raise ValueError("no further actions for this generation")
    entry = {"phase": phase, "id": fingerprint, "confirmedAt": event["confirmedAt"]}
    if "nodeUid" in event:
        entry["nodeUid"] = event["nodeUid"]
    if phase == "Maintenance":
        entry.update(bootId=event["bootId"], os=event["os"])
    return dict(state, phase=following, updated=event["confirmedAt"], history=[*state["history"], entry])


def archive(path, current, new):
    """Publish the completed generation before replacing the current checkpoint."""
    require(current["phase"] == "Complete" and new["generation"] > current["generation"],
            "a different operation owns this machine or this generation is stale")
    require(new["inventoryRevision"] > current["inventoryRevision"]
            and new["inventoryConfirmedAt"] >= current["updated"], "refresh inventory after completion")
    last = current["history"][-1]
    if current["target"] == "maintenance":
        cluster, uid = current["source"], current["sourceUid"]
        require(new["originalBoot"] == last["bootId"], "reconcile boot history first")
    else:
        cluster = current["target"]
        uid = last["nodeUid"] if cluster else None
    require((new["source"], new["sourceUid"]) == (cluster, uid), "reconcile previous membership first")
    saved = path.with_suffix(f'.{current["generation"]}.json')
    try:
        os.link(path, saved)
    except FileExistsError:
        # A retry may follow a crash between the link and atomic replacement.
        require(json.loads(saved.read_bytes()) == current, "conflicting archived history")
    sync_directory(path.parent)


def sync_directory(directory):
    fd = os.open(directory, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def record(directory, machine_id, update):
    """One local manager store. Serialize competing plans for the same machine."""
    key = hashlib.sha256(machine_id.encode()).hexdigest()
    path = directory / (key + ".json")
    with (directory / (key + ".lock")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        current = json.loads(path.read_bytes()) if path.exists() else None
        new = update(current)
        require(new["machineId"] == machine_id, "wrong machine")
        if current == new:
            return current
        if current and (new["operationId"], new["generation"]) != (current["operationId"], current["generation"]):
            archive(path, current, new)
        with tempfile.TemporaryDirectory(dir=directory) as tmp:
            candidate = Path(tmp) / "checkpoint"
            with candidate.open("x") as stream:
                os.fchmod(stream.fileno(), 0o600)
                json.dump(new, stream)
                stream.flush()
                os.fsync(stream.fileno())
            candidate.replace(path)
        sync_directory(directory)
        return new


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="private manager-owned state directory")
    parser.add_argument("input", type=Path, help="initial preview or a verified adapter observation")
    parser.add_argument("--inventory", type=Path, help="start a plan against this dated machine record")
    args = parser.parse_args()
    payload = json.loads(args.input.read_bytes())
    now = time.time()

    def apply(current):
        if args.inventory:
            new = begin(payload, json.loads(args.inventory.read_bytes()), now)
            if current and current["generation"] == new["generation"]:
                for k in new.keys() - {"updated", "inventoryConfirmedAt", "history", "phase"}:
                    require(current[k] == new[k], "conflicting plan for the same generation")
                return current
            return new
        require(current, "no active operation")
        require("authority" not in current, "a signed site command is required")
        return observe(current, payload, now)

    print(json.dumps(record(args.directory, payload["machineId"], apply), indent=2))


if __name__ == "__main__":
    main()
