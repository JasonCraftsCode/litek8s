"""Record optimized Cargo artifacts before installation, then verify the live executables."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import sys

# Same upstream 1.8.1 release pins as tests/common/agentgateway.rs.
GATEWAY = {
    "x86_64": "69ed119d794b772eaeab84e7384043a8557c3b336c7a1988284ad682549bb191",
    "aarch64": "c80655859647440468679f93644503860ac232016ebda57364db57cfc22c4a5e",
}
ACTOR = "litek8s-actors"
ACTOR_ROLES = {"coordinator", "runner", "connector", "bridge", "inventory"}
OPT_LEVELS = {"1", "2", "3", "s", "z"}


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def manifest(messages, expected=ACTOR):
    """Consume the successful build's Cargo JSON stream on the builder."""
    approved, builds = set(), {}
    finished = False
    for msg in messages:
        if finished:
            raise ValueError("expected a single Cargo build")
        reason = msg["reason"]
        if reason == "build-finished":
            if msg["success"] is not True:
                raise ValueError("Cargo build failed")
            finished = True
        elif reason == "build-script-executed" and "actors_optimized_release" in msg["cfgs"]:
            approved.add(msg["package_id"])
        elif reason == "compiler-artifact" and msg.get("executable") and msg["target"]["kind"] == ["bin"]:
            name = msg["target"]["name"]
            profile = msg["profile"]
            if (name in builds or msg["package_id"] not in approved or profile["test"] is not False
                    or profile["debug_assertions"] is not False or profile["opt_level"] not in OPT_LEVELS):
                raise ValueError(f"{name} requires a verified optimized --release build")
            builds[name] = {"profile": "release", "optLevel": profile["opt_level"], "debugAssertions": False,
                            "sha256": digest(Path(msg["executable"]))}
    if not finished or expected not in builds:
        raise ValueError("incomplete actor build")
    return builds


def verify(role, path, builds):
    if role == "gateway":
        record = {"program": "agentgateway", "release": "1.8.1", "sha256": GATEWAY.get(platform.machine())}
    else:
        name = ACTOR if role in ACTOR_ROLES else "site-verifier" if role == "verifier" else role
        build = builds.get(name, {})
        if (build.get("profile") != "release" or build.get("optLevel") not in OPT_LEVELS
                or build.get("debugAssertions") is not False):
            raise ValueError(f"{role} lacks verified optimized release metadata")
        record = {**build, "program": name}
    if digest(path) != record.get("sha256"):
        raise ValueError(f"{role} executable differs from the verified release")
    return record


def combined(actors, server):
    builds = manifest(actors)
    builds["litek8s"] = manifest(server, "litek8s")["litek8s"]
    if any(builds[name]["optLevel"] != "s" for name in (ACTOR, "litek8s")):
        raise ValueError("combined site requires the size-optimized server and actor release profiles")
    return builds


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site-server", type=Path, help="Cargo JSON from the dedicated site-server release build")
    args = parser.parse_args()
    actor_messages = map(json.loads, sys.stdin)
    if args.site_server:
        with args.site_server.open() as stream:
            result = combined(actor_messages, map(json.loads, stream))
    else:
        result = manifest(actor_messages)
    print(json.dumps(result, indent=2))
