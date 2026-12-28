"""Run a second, independent actor journal alongside the identity store."""

import json
import select
import socket
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROLES = ("actors_provision", "actors_runtime")
# PostgreSQL's local superuser socket stays inside its own container.
HBA = "local all postgres trust\n" + "".join(
    f"hostssl all actors_provision,actors_runtime {addr} cert\n"
    f"hostssl all identity {addr} scram-sha-256\n"
    for addr in ("127.0.0.1/32", "::1/128")
)

# Pass opaque TLS records through Docker exec. Do not publish a container
# port, mount a host directory or open an external network on either service.
RELAY = """
import os, select, socket
with socket.create_connection(("127.0.0.1",5432), timeout=5) as pg:
    while True:
        ready=select.select([pg,0],[],[],6)[0]
        if not ready:
            raise RuntimeError("idle PostgreSQL relay")
        if pg in ready:
            chunk=pg.recv(65536)
            if not chunk:
                break
            while chunk:
                chunk=chunk[os.write(1,chunk):]
        if 0 in ready:
            chunk=os.read(0,65536)
            if not chunk:
                break
            pg.sendall(chunk)
"""


def build():
    out = subprocess.check_output(
        [
            "dev/cargo",
            "build",
            "--manifest-path",
            "extensions/actors/Cargo.toml",
            "--features",
            "postgres",
            "--locked",
            "--example",
            "postgres-trial",
            "--message-format=json-render-diagnostics",
        ],
        cwd=HERE.parents[3],
    )
    [binary] = [
        msg["executable"]
        for msg in map(json.loads, out.splitlines())
        if msg.get("target", {}).get("name") == "postgres-trial"
        and msg.get("executable")
    ]
    return binary


def provision(lab):
    lab.sql(f"""
        CREATE ROLE identity LOGIN PASSWORD '{lab.dbpass}';
        CREATE ROLE actors_owner NOLOGIN;
        CREATE ROLE actors_runtime LOGIN;
        CREATE ROLE actors_provision LOGIN;
        CREATE DATABASE rauthy OWNER identity;
        CREATE DATABASE actors OWNER actors_owner;
        CREATE DATABASE restored OWNER identity;
        REVOKE ALL ON DATABASE rauthy,actors,restored FROM PUBLIC;
        GRANT CONNECT ON DATABASE actors TO actors_runtime, actors_provision;
    """)
    migration = HERE.parents[1] / "migrations/postgres.sql"
    lab.sql("SET ROLE actors_owner;\n" + migration.read_text(), "actors")


def isolation(lab, image):
    for role, allowed, denied in [
        ("identity", lab.dbname, "actors"),
        *((role, "actors", lab.dbname) for role in ROLES),
    ]:
        probe = lab.container("psql", image, ("sleep", "300"), network=True)
        files = {"ca.crt": lab.ca}
        if role == "identity":
            files["roles.pgpass"] = f"localhost:5432:*:identity:{lab.dbpass}\n"
        else:
            for suffix in (".key", ".pem"):
                files[role + suffix] = lab.docker(
                    "exec", lab.ids["probe"], "cat", "/tmp/" + role + suffix
                )
        lab.put(probe, "/tmp", files, 0)
        lab.docker("start", probe)
        test = """
            export PGPASSFILE=/tmp/roles.pgpass PGSSLMODE=verify-full PGSSLROOTCERT=/tmp/ca.crt
            if [ "$1" != identity ]; then
                export PGSSLCERT="/tmp/$1.pem" PGSSLKEY="/tmp/$1.key"
            fi
            psql -X -h localhost -U "$1" -d "$2" -Atc 'SELECT current_user' || exit 1
            if psql -X -h localhost -U "$1" -d "$3" -c 'SELECT current_user' 2>/tmp/err; then exit 1; fi
            grep -q 'permission denied for database' /tmp/err
        """
        if (
            lab.docker(
                "exec", probe, "sh", "-c", test, "sh", role, allowed, denied
            ).strip()
            != role.encode()
        ):
            raise RuntimeError("database isolation failed")
        lab.remove("psql")
    print("Database isolation verified for", lab.dbname, flush=True)


def journal(lab, command):
    role = ROLES[0] if command == "new" else ROLES[1]
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        config = lab.root / "pg.json"
        config.write_text(
            json.dumps(
                {
                    "host": "127.0.0.1",
                    "port": listener.getsockname()[1],
                    "database": "actors",
                    "user": role,
                    "ca": "lab.pem",
                    "identity": role + ".bundle",
                    "writerEpoch": 1,
                }
            )
        )
        with subprocess.Popen(
            [lab.binary, config, command, "separate"], cwd=lab.root
        ) as actor:
            end = time.monotonic() + 15
            try:
                while actor.poll() is None:
                    if time.monotonic() >= end:
                        raise RuntimeError("actor journal timeout")
                    if select.select([listener], [], [], 0.1)[0]:
                        with listener.accept()[0] as client:
                            subprocess.run(
                                [
                                    *lab.command,
                                    "exec",
                                    "-i",
                                    lab.ids["probe"],
                                    "python",
                                    "-c",
                                    RELAY,
                                ],
                                stdin=client,
                                stdout=client,
                                env=lab.docker_env,
                                timeout=8,
                                check=True,
                            )
                if actor.returncode:
                    raise RuntimeError("actor journal rejected " + command)
            finally:
                if actor.poll() is None:
                    actor.kill()
    print("PostgreSQL actor journal", command, "verified", flush=True)
