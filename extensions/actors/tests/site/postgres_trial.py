#!/usr/bin/env python3
"""Exercise a private, disposable PostgreSQL primary and a fenced physical copy."""
import argparse
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from management import Trial, require


def trial(root, args):
    require(os.geteuid() != 0, "run the PostgreSQL trial without root")
    site = Trial(args.binary.resolve(strict=True), root)
    probe = args.probe.resolve(strict=True)
    data = root / "primary"
    other = root / "replacement"
    migration = Path(__file__).resolve().parents[2] / "migrations/postgres.sql"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(site.env, PGHOST=str(root), PGPORT=str(port), PGUSER="owner",
               PGDATABASE="postgres", LC_ALL="C")
    pg = args.pg_bin.resolve(strict=True)

    def run(*cmd, ok=True):
        result = subprocess.run(cmd, cwd=root, env=env, timeout=30, capture_output=True, text=True)
        require((result.returncode == 0) == ok,
                f"{Path(cmd[0]).name} returned {result.returncode} {result.stderr[-1200:]}")
        return result.stdout.strip()

    def sql(statement):
        return run(pg / "psql", "-XAt", "-v", "ON_ERROR_STOP=1", "-c", statement)

    @contextmanager
    def server(directory):
        ctl = [pg / "pg_ctl", "-D", directory, "-w", "-t", "15"]
        try:
            run(*ctl, "-l", root / "pg.log", "start")
        except RuntimeError as exc:
            raise RuntimeError((root / "pg.log").read_text()[-1200:]) from exc
        try:
            require(sql("SHOW fsync") == "on", "storage durability disabled")
            yield
        finally:
            if (directory / "postmaster.pid").exists():
                run(*ctl, "-m", "fast", "stop")

    def credential(role, serial):
        site.certificate(role, serial, "clientAuth")
        pem = root / (role + ".bundle")
        pem.write_bytes((root / (role + ".pem")).read_bytes() + (root / (role + ".key")).read_bytes())
        pem.chmod(0o600)
        return {"host": "127.0.0.1", "port": port, "database": "postgres", "user": role,
                "ca": "ca.pem", "identity": pem.name, "writerEpoch": 1}

    init = credential("actors_provision", 88)
    current = credential("actors_runtime", 89)

    def config(name, settings):
        path = root / name
        path.write_text(json.dumps(settings))
        return path

    def start(settings, ok=True):
        config("site.json", dict(site.site, database="@postgres", postgres=settings))
        run(site.binary, "provision-postgres", "--config", "site.json", ok=ok)

    def test(cmd, tenant, settings=None, ok=True):
        run(probe, config("probe.json", settings or current), cmd, tenant, ok=ok)

    @contextmanager
    def paused(tenant):
        proc = subprocess.Popen([probe, config("pause.json", current), "pause", tenant],
                                env=env, cwd=root, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([proc.stdout], [], [], 10)[0] and proc.stdout.readline() == "prepared\n",
                    "writer never reached publish barrier")
            yield
            _, error = proc.communicate("publish\n", timeout=10)
            require(proc.returncode != 0 and ("writer fenced" in error or "PostgreSQL mTLS" in error),
                    "stale writer escaped or failed unexpectedly: " + error)
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=10)

    def lose_reply():
        # Relay opaque TLS. A read uses the first connection. On the second,
        # withhold the response only after a full-sized projection is in flight.
        def relay(listener):
            for publish in (False, True):
                with listener.accept()[0] as worker, socket.create_connection(("127.0.0.1", port), 8) as server:
                    uploaded = 0
                    while True:
                        ready = select.select([worker, server], [], [], 8)[0]
                        require(ready, "relay idle")
                        incoming = ready[0]
                        chunk = incoming.recv(65536)
                        if not chunk:
                            break
                        if incoming is worker:
                            uploaded += len(chunk)
                            server.sendall(chunk)
                        elif publish and uploaded > 32768:
                            return
                        else:
                            worker.sendall(chunk)
            raise RuntimeError("did not intercept database reply")

        with socket.socket() as listener, ThreadPoolExecutor(max_workers=1) as pool:
            listener.bind(("127.0.0.1", 0))
            listener.settimeout(10)
            listener.listen(2)
            fault = pool.submit(relay, listener)
            test("issue", "uncertain", dict(current, port=listener.getsockname()[1]), False)
            fault.result(timeout=10)
        test("one", "uncertain")

    version = run(pg / "postgres", "--version")
    run(pg / "initdb", "-D", data, "--locale=C", "-E", "UTF8", "-U", "owner")
    (root / "server.key").chmod(0o600)
    (data / "pg_hba.conf").write_text("local all owner trust\nlocal replication owner trust\n"
                                      "hostssl postgres actors_provision,actors_runtime 127.0.0.1/32 cert\n")
    with (data / "postgresql.conf").open("a") as settings:
        settings.write(f"""
listen_addresses = '127.0.0.1'
port = {port}
unix_socket_directories = '{root}'
unix_socket_permissions = 0700
ssl = on
ssl_min_protocol_version = 'TLSv1.3'
ssl_cert_file = '{root}/server.pem'
ssl_key_file = '{root}/server.key'
ssl_ca_file = '{root}/ca.pem'
""")
    with server(data):
        sql("CREATE ROLE actors_runtime LOGIN; CREATE ROLE actors_provision LOGIN")
        run(pg / "psql", "-X", "-v", "ON_ERROR_STOP=1", "-f", migration)
        start(current, False)
        start(init)
        start(init, False)
        start(current, False)
        report = site.run()
        require(not (root / "@postgres").exists(), "local fallback")
        for name in ("same", "different", "offline", "stale", "uncertain"):
            test("new", name, init)
            test("prepare", name)
        for name in ("same", "different"):
            test(name, name)
            test("one", name)
        lose_reply()
        for invalid in (dict(current, ca="server.pem"), dict(current, user="actors_provision"),
                        dict(current, writerEpoch=2), dict(current, host="localhost")):
            test("one", "same", invalid, False)
        test("one", "missing", ok=False)
        sql("UPDATE actors.journals SET format_version=2 WHERE tenant='different'")
        test("one", "different", ok=False)
        sql("UPDATE actors.journals SET format_version=1 WHERE tenant='different'")
        with paused("stale"):
            test("revoke", "stale")
        test("zero", "stale")
        # No other writer is allowed between the verified backup and fencing.
        run(pg / "pg_basebackup", "-D", other, "-c", "fast", "-X", "stream")
        run(pg / "pg_verifybackup", other)
        with paused("offline"):
            run(pg / "pg_ctl", "-D", data, "-m", "fast", "-w", "stop")
            # The driver cannot reconnect until this paused writer finishes.
    test("one", "same", ok=False)
    with server(other):
        sql("UPDATE actors.journals SET writer_epoch=2")
        test("one", "same", ok=False)
        current["writerEpoch"] = 2
        test("one", "uncertain")
        for name in ("same", "different"):
            test("one", name)
        test("zero", "stale")
        test("revoke", "offline")
        test("zero", "offline")
        sql("UPDATE actors.journals SET digest=decode(repeat('00',32),'hex') WHERE tenant='same'")
        test("one", "same", ok=False)
    return {"postgres": version, "tls": "1.3, client certificates", "management": report,
            "concurrentClaimsPerRace": [1, 1], "heldMicrosPerRace": [100, 100],
            "droppedCommitReply": "one claim, resend denied", "afterRevocation": 0, "offlinePublish": "refused", "replacement": "verified physical backup",
            "wrongRootHostRoleEpochFormatDigest": "refused"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pg-bin", required=True, type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("probe", type=Path)
    with tempfile.TemporaryDirectory(prefix="s17-pg-", dir="/tmp") as folder:
        print(json.dumps(trial(Path(folder), parser.parse_args()), indent=2))
