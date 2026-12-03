#!/usr/bin/env python3
"""Run the Spec 12 Raft encryption workload with a prebuilt native binary."""

import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import time
import zlib

SECRET = "/api/v1/namespaces/default/secrets"
CONFIGMAP = "/api/v1/namespaces/default/configmaps"
SERVERS = "/apis/server.litek8s.dev/v1/servers"
PRIVATE = "spec12-raft-private-value"
PUBLIC = "spec12-raft-public-value"
SEALED_LOG = b"\xfflitek8s:raft:entry:v1:"
SEALED_VALUE = b"\xfflitek8s:wal:aesgcm:v1:"
PATCHES = 20_050  # cross the production snapshot threshold with a voter stopped
SNAPSHOT_STAGING = re.compile(
    r"(?:snap-(?:write|receive)-[A-Za-z0-9]{6}\.tmp|\.tmp[A-Za-z0-9]{6}|"
    r"incoming-[0-9a-f]{1,16}\.snap|snap-[0-9]{20}-[0-9]{10,20}\.snap\.tmp)"
)


def ports(count):
    sockets = [socket.socket() for _ in range(count)]
    try:
        for listener in sockets:
            listener.bind(("127.0.0.1", 0))
        return [listener.getsockname()[1] for listener in sockets]
    finally:
        for listener in sockets:
            listener.close()


def api(port, path, method="GET", body=None):
    # Each operation uses an independent connection on every comparison arm.
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        conn.request(method, path, json.dumps(body) if body is not None else None,
                     {"Content-Type": "application/merge-patch+json" if method == "PATCH" else "application/json"})
        response = conn.getresponse()
        payload = response.read()
        if not 200 <= response.status < 300:
            raise RuntimeError(f"{method} {path} returned {response.status}: {payload[:200]!r}")
        return payload if path == "/readyz" else json.loads(payload)
    finally:
        conn.close()


def until(label, check, seconds=60):
    began = time.monotonic()
    last_error = None
    while time.monotonic() - began < seconds:
        try:
            result = check()
            if result:
                return result, time.monotonic() - began
        except (OSError, ValueError, RuntimeError, http.client.HTTPException) as error:
            last_error = error
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for {label}: {last_error}")


def policy(path, keys):
    path.write_text(json.dumps({
        "apiVersion": "apiserver.config.k8s.io/v1", "kind": "EncryptionConfiguration",
        "resources": [{"resources": ["secrets"], "providers": [{"aesgcm": {"keys": [
            {"name": name, "secret": base64.b64encode(key).decode()} for name, key in keys
        ]}}]}],
    }))


def log_payloads(path):
    data = path.read_bytes()
    cursor = 0
    while cursor + 8 <= len(data):
        size, crc = struct.unpack_from("<II", data, cursor)
        if size == crc == 0:
            assert not any(data[cursor:]), path
            return
        cursor += 8
        record = data[cursor:cursor + size]
        assert len(record) == size and zlib.crc32(record) == crc, path
        yield record
        cursor += size
    assert cursor == len(data), path


def inspect_disk(dirs, encrypted, snapshots, snapshot_key="new"):
    evidence = {}
    for data in dirs:
        logs = sorted((data / "raft/log").glob("log-*.seg"))
        snap_dir = data / "raft/snapshots"
        snaps = sorted(snap_dir.glob("snap-*.snap"))
        assert logs and (snaps or not snapshots), data
        evidence[data.name] = {}
        for path in logs + snaps:
            is_log = path in logs
            records = log_payloads(path) if is_log else path.read_bytes().splitlines()[1:]
            names = set()
            private_count = public_count = 0
            for record in records:
                if is_log and record.startswith(SEALED_LOG):
                    record = record.split(b"\n", 1)[1]
                    assert record.startswith(SEALED_VALUE), path
                if record.startswith(SEALED_VALUE):
                    envelope = json.loads(record[len(SEALED_VALUE):])
                    if envelope["key"]["name"] == "seal-probe":
                        names.add(envelope["name"])
                private_count += PRIVATE.encode() in record
                public_count += PUBLIC.encode() in record
            if encrypted:
                assert private_count == 0, path
            evidence[data.name][path.name] = {
                "bytes": path.stat().st_size, "key_names": sorted(names),
                "plaintext_secret_markers": private_count, "plaintext_control_markers": public_count,
            }
        by_file = evidence[data.name]
        for path in sorted(snap_dir.iterdir()):
            if not SNAPSHOT_STAGING.fullmatch(path.name) or path.is_symlink() or not path.is_file():
                continue
            try:
                staged = path.read_bytes()
            except FileNotFoundError:
                continue  # a live snapshot worker finished with this name
            by_file[path.name] = {
                "staging": True, "bytes": len(staged),
                "plaintext_secret_markers": staged.count(PRIVATE.encode()),
                "plaintext_control_markers": staged.count(PUBLIC.encode()),
            }
            if encrypted:
                assert not by_file[path.name]["plaintext_secret_markers"], path
        if snapshots:
            snap = by_file[snaps[-1].name]
            assert snap["plaintext_control_markers"] == 1, data
            if encrypted:
                assert snap["key_names"] == [snapshot_key], data
            else:
                assert snap["plaintext_secret_markers"] == 1, data
        else:
            assert sum(by_file[path.name]["plaintext_control_markers"] for path in logs) >= 1, data
            if encrypted:
                assert any(by_file[path.name]["key_names"] == ["old"] for path in logs), data
            else:
                assert any(by_file[path.name]["plaintext_secret_markers"] for path in logs), data
    return evidence


def durable_hashes(path):
    return {str(file.relative_to(path)): hashlib.sha256(file.read_bytes()).hexdigest()
            for file in (path / "raft").rglob("*") if file.is_file()}


def run(binary, root, encrypted):
    dirs = [root / f"s{i + 1}" for i in range(4)]
    member_ports = ports(2 * len(dirs))
    voters = dirs[:3]
    learner = len(voters)
    processes = {}
    env = {**os.environ, "LITEK8S_HOME": str(root / "home"), "KUBECONFIG": str(root / "s1.kubeconfig"),
           "LITEK8S_RAFT_HEARTBEAT_MS": "100"}
    for flag in ("LITEK8S_TOKEN", "LITEK8S_HA_NO_EXIT", "LITEK8S_HA_FAULTS", "LITEK8S_RAFT_LOG"):
        env.pop(flag, None)
    results = {"encrypted": encrypted, "binary": str(binary), "patch_count": PATCHES, "restarts_s": []}
    old, new = os.urandom(32), os.urandom(32)
    configs = {"old": [("old", old)], "stage": [("old", old), ("new", new)],
               "new": [("new", new), ("old", old)], "wrong": [("new", os.urandom(32)), ("old", old)],
               "unknown": [("unrelated", os.urandom(32))], "retired": [("new", new)]}
    if encrypted:
        for name, keys in configs.items():
            policy(root / (name + ".json"), keys)

    def join_env():
        return {**env, "LITEK8S_TOKEN": (dirs[0] / "join-token").read_text().strip()}

    def start(i, config, *, init=False, join=False):
        command = [str(binary), "apiserver", "--no-node", "--no-cluster-dns", "--in-cluster-port", "0",
                   "--authorization-mode", "AlwaysAllow", "--node-name", dirs[i].name,
                   "--listen", f"127.0.0.1:{member_ports[i]}", "--raft-port", str(member_ports[i + len(dirs)]),
                   "--advertise-address", "127.0.0.1", "--data-dir", str(dirs[i]),
                   "--kubeconfig", str(root / (dirs[i].name + ".kubeconfig"))]
        if encrypted and config:
            command += ["--encryption-provider-config", str(root / (config + ".json"))]
        if init:
            command += ["--cluster-init"]
        if join:
            command += ["--server", f"https://127.0.0.1:{member_ports[0]}"]
        with (root / (dirs[i].name + ".log")).open("ab") as output:
            processes[i] = subprocess.Popen(command, env=join_env() if join else env, stdout=output, stderr=output)

    def stop(i, crash=False):
        process = processes.pop(i)
        if process.poll() is None:
            process.kill() if crash else process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

    def get(i, path, method="GET", body=None):
        return api(member_ports[i], path, method, body)

    def current_leader(peers):
        for i in peers:
            try:
                state = get(i, SERVERS)
            except (OSError, ValueError, RuntimeError, http.client.HTTPException):
                continue
            for server in state["servers"]:
                if server["leader"] and server["voter"]:
                    leader = int(server["name"][1:]) - 1
                    if leader in peers:
                        return (leader,)
        return None

    def read_everywhere(value):
        def read_value(i):
            obj = get(i, SECRET + "/seal-probe")
            return obj if obj["data"]["marker"] == value else None

        revisions = set()
        for i in processes:
            obj, _ = until(f"{dirs[i].name} reads the expected value", lambda: read_value(i))
            revision = obj["metadata"]["resourceVersion"]
            assert int(revision) > 0
            revisions.add(revision)
        return revisions

    def ready(i):
        _, elapsed = until(f"{dirs[i].name} ready", lambda: get(i, "/readyz"))
        return elapsed

    def restart(i, config):
        stop(i)
        start(i, config)
        results["restarts_s"].append(ready(i))

    def patch(i, serial):
        marker = base64.b64encode(f"{PRIVATE}-{serial:05d}".encode()).decode()
        body = {"metadata": {"annotations": {"fixture.example/serial": f"{PRIVATE}-{serial:05d}"}},
                "data": {"marker": marker, "load": "eHh4" * 384}}
        return get(i, SECRET + "/seal-probe", "PATCH", body)

    def purged_index(i):
        path = dirs[i] / "raft/log/purged.json"
        return json.loads(path.read_bytes())["index"] if path.exists() else 0

    try:
        start(0, "old", init=True)
        ready(0)
        until("default namespace", lambda: get(0, "/api/v1/namespaces/default"))
        for i in (1, 2):
            start(i, "old", join=True)
            ready(i)
        until("three voters", lambda: sum(s["voter"] for s in get(0, SERVERS)["servers"]) == 3)
        initial = base64.b64encode(PRIVATE.encode()).decode()
        secret = {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "seal-probe", "annotations": {"fixture.example/serial": PRIVATE}}, "data": {"marker": initial}}
        control = {"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "plain-probe"}, "data": {"marker": PUBLIC}}
        get(1, SECRET, "POST", secret)
        get(2, CONFIGMAP, "POST", control)
        assert len(read_everywhere(initial)) == 1
        for i in range(3):
            assert get(i, CONFIGMAP + "/plain-probe")["data"]["marker"] == PUBLIC
        results["initial_disk"] = inspect_disk(voters, encrypted, snapshots=False)

        (leader,), _ = until("leader before staging keys", lambda: current_leader(set(processes)))
        for i in sorted(range(3), key=lambda i: i == leader):
            restart(i, "stage")
        (leader,), _ = until("old-key leader before failover", lambda: current_leader(set(processes)))
        for i in sorted(set(processes) - {leader}):
            restart(i, "new")
        assert current_leader(set(processes)) == (leader,), "leadership changed before the scheduled failover"
        failed_at = time.monotonic()
        stop(leader, crash=True)
        (survivor,), _ = until("a new leader", lambda: current_leader(set(processes)))
        after_failover, _ = until("first write after failover", lambda: patch(survivor, 0))
        results["failover_to_ack_s"] = time.monotonic() - failed_at
        start(leader, "new")
        ready(leader)
        recent = read_everywhere(after_failover["data"]["marker"])
        assert recent == {after_failover["metadata"]["resourceVersion"]}

        (active,), _ = until("leader before lag", lambda: current_leader(set(processes)))
        lagger = next(i for i in sorted(processes) if i != active)
        lag_point = get(active, SERVERS)["last_log_index"]
        lagger_segments = list((dirs[lagger] / "raft/log").glob("log-*.seg"))
        stderr_at = (root / (dirs[lagger].name + ".log")).stat().st_size
        stop(lagger)
        started = time.monotonic()
        samples = []
        first_snapshot = None
        for serial in range(1, PATCHES + 1):
            began = time.monotonic()
            latest = patch(active, serial)
            samples.append(time.monotonic() - began)
            if first_snapshot is None and serial % 100 == 0 and purged_index(active) > lag_point:
                first_snapshot = {"patch": serial, "elapsed_s": time.monotonic() - started}
        ordered = sorted(samples)
        results["patch_latency_s"] = {"median": ordered[len(samples) // 2], "p99": ordered[int(len(samples) * 0.99)], "total": sum(samples)}
        _, elapsed = until("snapshot covering the lagging member's log", lambda: purged_index(active) > lag_point)
        results["snapshot_purge_wait_after_last_patch_s"] = elapsed
        results["snapshot_purge_observed"] = first_snapshot or {"patch": PATCHES, "elapsed_s": time.monotonic() - started}
        recovery_start = time.monotonic()
        start(lagger, "new")
        results["lagger_start_to_ready_s"] = ready(lagger)
        until("lagging member reads the latest revision", lambda: get(lagger, SECRET + "/seal-probe")["metadata"]["resourceVersion"] == latest["metadata"]["resourceVersion"])
        results["lagger_start_to_value_s"] = time.monotonic() - recovery_start
        assert len(read_everywhere(latest["data"]["marker"])) == 1
        assert b"installing a snapshot up to log index" in (root / (dirs[lagger].name + ".log")).read_bytes()[stderr_at:]
        until("lagging member persists its new purge point", lambda: purged_index(lagger) > lag_point)
        if encrypted:
            until("lagging member removes its covered segments", lambda: not any(path.exists() for path in lagger_segments))
        until("all members have snapshots", lambda: all(any((data / "raft/snapshots").glob("snap-*.snap")) for data in voters))
        # Pause the lagger to make rejection tests and disk checks repeatable.
        stop(lagger)
        outcomes = {}
        abandoned = []
        if encrypted:
            # A failed startup must leave these for inspection. A successful
            # startup should remove both the old and current naming schemes.
            for name in (".tmpOld123", "incoming-fa11.snap", "snap-00000000000000000001-0000000001.snap.tmp",
                         "snap-write-New123.tmp", "snap-receive-New123.tmp"):
                path = dirs[lagger] / "raft/snapshots" / name
                path.write_bytes(b"abandoned snapshot staging fixture\n")
                abandoned.append(path)
            before = durable_hashes(dirs[lagger])
            for cfg, error in [(None, "requires --encryption-provider-config"), ("unknown", "missing decryption key"), ("wrong", "failed authentication")]:
                log = root / (dirs[lagger].name + ".log")
                at = log.stat().st_size
                start(lagger, cfg)
                status = processes[lagger].wait(timeout=20)
                assert status != 0 and error.encode() in log.read_bytes()[at:], (cfg, status)
                assert durable_hashes(dirs[lagger]) == before, cfg
                outcomes[str(cfg)] = status
                stop(lagger)
        results["rejected_starts"] = outcomes
        results["final_disk"] = inspect_disk(voters, encrypted, snapshots=True)
        assert all(results["final_disk"][dirs[lagger].name][path.name]["staging"] for path in abandoned)
        start(lagger, "new")
        ready(lagger)
        assert not any(path.exists() for path in abandoned), abandoned

        def compacted_leader():
            leader = current_leader(set(processes))
            if leader and purged_index(leader[0]) > lag_point:
                return purged_index(leader[0])
            return None

        compacted, _ = until("current leader has compacted before the fresh join", compacted_leader)
        assert not dirs[learner].exists(), dirs[learner]
        start(learner, "stage", join=True)  # write with old; the sender writes with new
        learner_ready = ready(learner)
        until("new learner is promoted",
              lambda: (dirs[learner] / "raft/joined").is_file()
              and any(s["name"] == dirs[learner].name and s["voter"] for s in get(0, SERVERS)["servers"]))
        assert read_everywhere(latest["data"]["marker"]) == {latest["metadata"]["resourceVersion"]}
        assert get(learner, CONFIGMAP + "/plain-probe")["data"]["marker"] == PUBLIC
        learner_log = (root / (dirs[learner].name + ".log")).read_bytes()
        assert any(f"adding server {dirs[learner].name} (".encode() in (root / (data.name + ".log")).read_bytes()
                   for data in voters)
        learner_snap = max((dirs[learner] / "raft/snapshots").glob("snap-*.snap"))
        with learner_snap.open("rb") as snapshot_file:
            installed_index = json.loads(snapshot_file.readline())["meta"]["last_log_id"]["index"]
        assert installed_index >= compacted > lag_point, (installed_index, compacted, lag_point)
        assert f"installing a snapshot up to log index Some({installed_index})".encode() in learner_log
        results["learner"] = {
            "start_to_ready_s": learner_ready, "promoted": True,
            "snapshot_index": installed_index, "source_purged_index": compacted,
            "resource_version": latest["metadata"]["resourceVersion"],
            "disk": inspect_disk([dirs[learner]], encrypted, snapshots=True, snapshot_key="old"),
        }
        subprocess.run(
            [str(binary), "server", "remove", dirs[learner].name, "--server", f"https://127.0.0.1:{member_ports[0]}"],
            env=join_env(), check=True, timeout=70,
        )
        stop(learner)
        until("three original voters after learner removal",
              lambda: {s["name"] for s in get(0, SERVERS)["servers"] if s["voter"]} == {data.name for data in voters})
        stop(lagger)

        # The workload rotates whole segments and catches the last voter up by
        # snapshot, so no member should still require the old key.
        start(lagger, "retired")
        ready(lagger)
        for i in sorted(processes):
            if i != lagger:
                restart(i, "retired")
        assert read_everywhere(latest["data"]["marker"]) == {latest["metadata"]["resourceVersion"]}
        results["final_resource_version"] = latest["metadata"]["resourceVersion"]
        results["binary_bytes"] = binary.stat().st_size
        (root / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    finally:
        for i in list(processes):
            stop(i)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out", type=Path, help="new private directory for all test state and results")
    parser.add_argument("--encrypted", action="store_true", help="enable encryption on every member")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    assert binary.is_file() and os.access(binary, os.X_OK), binary
    os.umask(0o077)
    root = args.out.resolve()
    root.mkdir(mode=0o700)
    run(binary, root, args.encrypted)


if __name__ == "__main__":
    main()
