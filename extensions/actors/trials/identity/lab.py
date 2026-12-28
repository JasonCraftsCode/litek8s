"""Disposable Rauthy storage and sign-in rehearsal inside an isolated Docker VM."""

import argparse
import base64
import hashlib
import io
import json
import os
import secrets
import select
import socket
import subprocess
import tarfile
import tempfile
import time
from pathlib import Path

import cost
import databases

RAUTHY = "ghcr.io/sebadob/rauthy@sha256:21d2ecaa95c5dc47f40182d427ae3c3fb8645e0241cbf9833f904e5cd529f423"
POSTGRES = (
    "postgres@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325"
)
PROBE = "mcr.microsoft.com/playwright/python@sha256:640d578aae63cfb632461d1b0aecb01414e4e020864ac3dd45a868dc0eff3078"
API = "https://actors.example/v1alpha1"
MCP = "https://actors.example/mcp"
CLUSTER = "https://kubernetes.example"
ISSUER = "https://localhost:8443/auth/v1"
USER = "StableUser00000000000001"
KEY_USER = "StableUser00000000000002"
CALLBACK = "https://localhost:8444/callback"
HERE = Path(__file__).resolve().parent


def require(ok, condition):
    if not ok:
        raise RuntimeError(condition)


class Lab:
    def __init__(self, socket, root):
        require(
            socket.is_socket() and socket.is_absolute(),
            "specify an isolated Docker socket",
        )
        self.root = root
        self.cost = None
        self.startup = {}
        self.command = ["docker", "--config", str(root), "--host", f"unix://{socket}"]
        self.containers = set()
        self.prefix = "lk-idp-" + secrets.token_hex(6)
        self.secret = secrets.token_hex(32)
        self.password = "Ad!" + secrets.token_urlsafe(26) + "9"
        self.machine = secrets.token_hex(32)
        self.dbpass = secrets.token_hex(24)
        self.dbname = "rauthy"
        self.ids = {}

        self.api = "API-Key identity$" + self.secret
        self.key_id = secrets.token_hex(8)
        self.encryption = (
            self.key_id + "/" + base64.b64encode(secrets.token_bytes(32)).decode()
        )
        self.raft = secrets.token_hex(24)
        self.cluster = secrets.token_hex(24)

    @property
    def docker_env(self):
        return {
            k: v for k, v in os.environ.items() if not k.startswith(("DOCKER_", "KUBE"))
        }

    def docker(self, *args, data=None, timeout=90):
        process = subprocess.run(
            [*self.command, *args],
            input=data,
            capture_output=True,
            check=False,
            env=self.docker_env,
            timeout=timeout,
        )
        if process.returncode:
            # Never include raw logs, headers, passwords, or token JSON.
            reason = "Docker " + args[0] + " failed"
            lines = process.stderr.decode(errors="replace").splitlines()
            if lines and lines[-1].startswith("RuntimeError: "):
                reason += " (" + lines[-1][:135] + ")"
            raise RuntimeError(reason)
        return process.stdout

    def container(self, role, image, command=(), *, network=None, options=()):
        name = self.prefix + "-" + role
        net = "container:" + self.ids["probe"] if network else "none"
        container = (
            self.docker(
                "create",
                "--pull=never",
                "--network",
                net,
                "--name",
                name,
                "--label",
                "litek8s.actor.disposable=" + self.prefix,
                *options,
                image,
                *command,
            )
            .decode()
            .strip()
        )
        self.containers.add(container)
        self.ids[role] = container
        return container

    def remove(self, role):
        container = self.ids.pop(role)
        self.docker("rm", "-fv", container)
        self.containers.remove(container)

    def cleanup(self):
        for cid in sorted(self.containers, key=lambda x: x == self.ids.get("probe")):
            self.docker("rm", "-fv", cid)

    def put(self, cid, path, files, uid):
        buf = io.BytesIO()
        with tarfile.open(mode="w", fileobj=buf) as tar:
            for name, value in files.items():
                data = value if isinstance(value, bytes) else value.encode()
                info = tarfile.TarInfo(name)
                info.mode = 0o600
                info.uid = uid
                info.gid = uid
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        self.docker("cp", "-a", "-", cid + ":" + path, data=buf.getvalue())

    def assets(self, fetch):
        require(
            self.docker("context", "show").strip() == b"default",
            "unexpected Docker context",
        )
        require(not self.docker("ps", "-aq").strip(), "use a dedicated empty Docker VM")
        print(
            "Dedicated engine",
            self.docker(
                "info", "--format", "{{.Name}} {{.Architecture}} {{.ServerVersion}}"
            )
            .decode()
            .strip(),
            flush=True,
        )
        for image in [RAUTHY, POSTGRES, PROBE]:
            if fetch:
                self.docker("pull", image, timeout=600)
            self.docker("image", "inspect", image)
        # The download container has no access to the fixture or credentials.
        # Only it uses outbound networking. The test network is loopback-only.
        return self.docker(
            "run",
            "--rm",
            "-i",
            "--pull=never",
            PROBE,
            "sh",
            "-ec",
            "cat >/tmp/wheels.txt; python -m pip download --disable-pip-version-check --only-binary=:all: --require-hashes -r /tmp/wheels.txt --dest /tmp/wheels >&2; tar -C /tmp/wheels -cf - .",
            data=(HERE / "wheels.txt").read_bytes(),
            timeout=300,
        )

    def start_probe(self, wheels):
        self.container("probe", PROBE, ("sleep", "infinity"))
        probe = self.ids["probe"]
        self.docker("start", probe)
        self.docker("exec", probe, "mkdir", "/tmp/wheels")
        self.docker("cp", "-", probe + ":/tmp/wheels", data=wheels)
        self.put(probe, "/tmp", {"wheels.txt": (HERE / "wheels.txt").read_bytes()}, 0)
        self.docker(
            "exec",
            probe,
            "python",
            "-m",
            "pip",
            "install",
            "--no-index",
            "--find-links=/tmp/wheels",
            "--require-hashes",
            "-r",
            "/tmp/wheels.txt",
        )
        self.docker(
            "exec",
            probe,
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "/tmp/ca.key",
            "-out",
            "/tmp/ca.pem",
            "-subj",
            "/CN=Lab CA",
            "-days",
            "1",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
        )
        self.ca = self.docker("exec", probe, "cat", "/tmp/ca.pem")
        self.put(
            probe,
            "/tmp",
            {
                "client": "basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n",
                "extensions": "basicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n",
            },
            0,
        )

        def leaf(name, client=False):
            path = "/tmp/" + name
            self.docker(
                "exec",
                probe,
                "openssl",
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-out",
                path + ".csr",
                "-keyout",
                path + ".key",
                "-subj",
                "/CN=" + (name if client else "localhost"),
            )
            self.docker(
                "exec",
                probe,
                "openssl",
                "x509",
                "-req",
                "-CA",
                "/tmp/ca.pem",
                "-CAkey",
                "/tmp/ca.key",
                "-in",
                path + ".csr",
                "-out",
                path + ".pem",
                "-days",
                "1",
                "-extfile",
                "/tmp/client" if client else "/tmp/extensions",
            )
            return tuple(
                self.docker("exec", probe, "cat", path + suffix)
                for suffix in [".pem", ".key"]
            )

        self.cert, self.key = leaf("tls")
        self.pgcert, self.pgkey = leaf("db")
        (self.root / "lab.pem").write_bytes(self.ca)
        for role in databases.ROLES:
            certificate, key = leaf(role, True)
            path = self.root / (role + ".bundle")
            path.touch(mode=0o600)
            path.write_bytes(certificate + key)

    def seed(self):
        client = lambda name, secret: {
            "id": name,
            "name": name,
            "enabled": True,
            "flows_enabled": ["client_credentials"]
            if secret
            else ["authorization_code"],
            "secret": {"Plain": secret} if secret else None,
            "redirect_uris": [CALLBACK],
            "access_token_alg": "RS256",
            "id_token_alg": "RS256",
            "auth_code_lifetime": 90,
            "access_token_lifetime": 180,
            "scopes": ["openid", "profile"]
            if name == "kubernetes"
            else ["openid", "actors:read"]
            if secret
            else [
                "openid",
                "profile",
                "groups",
                "actors:read",
                "actors:propose",
                "actors:review",
            ],
            "default_scopes": ["openid"],
            "force_mfa": False,
            "challenges": ["S256"] if not secret else None,
        }
        seed = {
            "api_keys": [
                {
                    "name": "identity",
                    "secret": {"Plain": self.secret},
                    "access": [
                        {"group": scope, "access_rights": ["read", "update"]}
                        for scope in ["Users", "Clients", "Secrets"]
                    ],
                }
            ],
            "groups": [{"name": "assistants"}, {"name": "temporary"}],
            "scopes": [
                {"name": s} for s in ["actors:read", "actors:propose", "actors:review"]
            ],
            "clients": [
                client("actor-login", None),
                client("kubernetes", None),
                client("machine", self.machine),
            ],
            "users": [
                {
                    "id": USER,
                    "email": "alex@localhost",
                    "given_name": "Alex",
                    "language": "en",
                    "password": {"Plain": self.password},
                    "roles": ["user"],
                    "groups": ["assistants", "temporary"],
                    "enabled": True,
                    "email_verified": True,
                }
            ],
        }
        seed["users"].append(
            {**seed["users"][0], "id": KEY_USER, "email": "key@localhost", "groups": []}
        )
        return {"bootstrap/" + k + ".json": json.dumps(v) for k, v in seed.items()}

    def start_idp(self, mode, backup=None):
        pg = mode != "embedded"
        cfg = (
            f"""
[access]
pqc_signatures_enabled=true
[cluster]
node_id=1
nodes=["1 localhost:8100 localhost:8200"]
secret_raft="{self.raft}"
secret_api="{self.cluster}"
[bootstrap]
admin_email="admin@localhost"
password_plain="{self.password}"
bootstrap_dir="/app/bootstrap"
[database]
hiqlite={str(not pg).lower()}
pg_host="localhost"
pg_user="identity"
pg_password="{self.dbpass}"
pg_db_name="{self.dbname}"
pg_tls="require"
pg_tls_no_verify=false
pg_tls_root_ca="""
            + "'''"
            + self.ca.decode()
            + "'''"
            + f"""
[email]
rauthy_admin_email="admin@localhost"
[encryption]
keys=["{self.encryption}"]
key_active="{self.key_id}"
[mfa]
admin_force_mfa=false
[pow]
difficulty=10
[server]
port_https=8443
scheme="https"
pub_url="localhost:8443"
http_workers=1
metrics_enable=false
[tls]
cert_path="/app/tls.pem"
key_path="/app/tls.key"
[webauthn]
passkey_reg_type="resident_key"
rp_id="localhost"
rp_origin="https://localhost:8443"
"""
        )
        idp = self.container(
            "idp", RAUTHY, ("serve", "--config-file", "/app/fixture.toml"), network=True
        )
        files = {"fixture.toml": cfg, "tls.pem": self.cert, "tls.key": self.key}
        if not pg:
            files.update(self.seed())
        if backup:
            # This release checks the local Hiqlite state machine's schema
            # version before opening the separate migration source.
            self.docker("cp", "-a", "-", idp + ":/app/data", data=self.hql)
            files[".env"] = "MIGRATE_DB_FROM=sqlite:/app/source.sqlite\n"
            files["source.sqlite"] = backup
        self.put(idp, "/app", files, 10001)
        started = time.monotonic_ns()
        self.docker("start", idp)
        for _ in range(100):
            if (
                self.docker("inspect", "-f", "{{.State.Running}}", idp).strip()
                != b"true"
            ):
                raise RuntimeError("Rauthy exited during " + mode)
            state = self.docker(
                "exec",
                self.ids["probe"],
                "python",
                "-c",
                'import ssl,urllib.request;\ntry:\n print(urllib.request.urlopen("https://localhost:8443/auth/v1/.well-known/openid-configuration",context=ssl.create_default_context(cafile="/tmp/ca.pem"),timeout=1).status)\nexcept Exception: print(0)',
            )
            if state.strip() == b"200":
                self.startup[mode] = (time.monotonic_ns() - started) // 1000
                print(mode, "OIDC discovery available", flush=True)
                return
            time.sleep(0.5)
        raise RuntimeError("issuer readiness deadline")

    def check(self, phase, configure=False, group=True, remove=False):
        probe = self.ids["probe"]
        self.put(probe, "/tmp", {"probe.py": (HERE / "probe.py").read_bytes()}, 0)
        pub = self.docker(
            "exec",
            probe,
            "openssl",
            "pkey",
            "-in",
            "/tmp/tls.key",
            "-pubout",
            "-outform",
            "DER",
        )
        data = {
            "issuer": ISSUER,
            "resources": [API, MCP, CLUSTER],
            "callback": CALLBACK,
            "spki": base64.b64encode(hashlib.sha256(pub).digest()).decode(),
            "user": USER,
            "key_user": KEY_USER,
            "admin": self.api,
            "machine": self.machine,
            "password": self.password,
            "configure": configure,
            "group": group,
            "remove": remove,
            "rotate": phase == "restart-0",
        }
        result = json.loads(
            self.docker(
                "exec",
                "-i",
                probe,
                "python",
                "/tmp/probe.py",
                data=json.dumps(data).encode(),
            )
        )
        print(
            phase,
            "PKCE, password, passkey, service credentials and audience checks passed",
            flush=True,
        )
        self.send({"phase": phase, **result})
        if self.cost is not None and phase in ("embedded", "restart-1"):
            backend = "hiqlite" if phase == "embedded" else "postgres"
            self.cost[backend] = cost.measure(self, PROBE, data)

    def send(self, package):
        self.peer.sendall(json.dumps(package).encode() + b"\n")
        require(
            self.reply.readline() == b"verified\n",
            "actor lifecycle check failed at " + package["phase"],
        )

    def stop_idp(self):
        self.docker("stop", "--time", "30", self.ids["idp"])
        self.remove("idp")

    def embedded_backup(self):
        idp = self.ids["idp"]
        self.docker("stop", "--time", "30", idp)
        self.hql = self.docker("cp", idp + ":/app/data/.", "-")
        source = self.docker("cp", idp + ":/app/data/state_machine/db/.", "-")
        probe = self.ids["probe"]
        self.docker("exec", probe, "mkdir", "-m", "700", "/tmp/embedded")
        self.docker("cp", "-", probe + ":/tmp/embedded", data=source)
        # A stopped Hiqlite node may still have committed pages in its WAL.
        # Make a consistent SQLite backup, including those pages, before migration.
        export = """import sqlite3,sys
from pathlib import Path
source=sqlite3.connect("file:/tmp/embedded/hiqlite.db?mode=ro",uri=True)
backup=sqlite3.connect("/tmp/embedded/export.db")
source.backup(backup)
if backup.execute("pragma integrity_check").fetchone()[0]!="ok" or not backup.execute("SELECT count(*) FROM config").fetchone()[0]:
    raise RuntimeError("invalid source backup")
backup.close()
sys.stdout.buffer.write(Path("/tmp/embedded/export.db").read_bytes())
"""
        backup = self.docker("exec", probe, "python", "-c", export)
        require(backup.startswith(b"SQLite format 3"), "missing embedded snapshot")
        self.remove("idp")
        return backup

    def pg(self, *args, data=None):
        return self.docker("exec", "-i", self.ids["pg"], *args, data=data)

    def sql(self, query, db="postgres"):
        return (
            self.pg(
                "psql",
                "-X",
                "-qAt",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "postgres",
                "-d",
                db,
                data=query.encode(),
            )
            .decode()
            .strip()
        )

    def start_pg(self):
        pg = self.container(
            "pg",
            POSTGRES,
            (
                "postgres",
                "-c",
                "listen_addresses=localhost",
                "-c",
                "ssl=on",
                "-c",
                "ssl_key_file=/tmp/server.key",
                "-c",
                "ssl_cert_file=/tmp/server.crt",
                "-c",
                "ssl_ca_file=/tmp/ca.crt",
                "-c",
                "hba_file=/tmp/pg_hba.conf",
            ),
            network=True,
            options=(
                "-e",
                "POSTGRES_PASSWORD_FILE=/tmp/password",
            ),
        )
        self.put(
            pg,
            "/tmp",
            {
                "server.key": self.pgkey,
                "server.crt": self.pgcert,
                "ca.crt": self.ca,
                "password": secrets.token_hex(24),
                "pg_hba.conf": databases.HBA,
            },
            70,
        )
        started = time.monotonic_ns()
        self.docker("start", pg)
        for _ in range(60):
            if (
                self.pg(
                    "sh",
                    "-c",
                    "pg_isready -h localhost -U postgres -q && echo ready || true",
                ).strip()
                == b"ready"
            ):
                break
            time.sleep(0.25)
        else:
            raise RuntimeError("PostgreSQL not ready")
        self.startup["postgresService"] = (time.monotonic_ns() - started) // 1000
        version = self.sql("show server_version")
        if self.cost is not None:
            self.cost["postgresVersion"] = version
        print("PostgreSQL", version, flush=True)
        databases.provision(self)

    def empty(self):
        require(
            self.sql(
                "SELECT count(*) FROM pg_tables WHERE schemaname='public'", self.dbname
            )
            == "0",
            "nonempty migration target",
        )

    def run(self, wheels):
        self.start_probe(wheels)
        self.start_idp("embedded")
        self.check("embedded", configure=True)
        backup = self.embedded_backup()
        self.start_pg()
        self.empty()
        self.start_idp("migration", backup)
        self.check("migration")
        databases.journal(self, "new")
        databases.journal(self, "prepare")
        databases.isolation(self, POSTGRES)
        self.stop_idp()
        for restart in range(2):
            self.start_idp("postgres-" + str(restart))
            require(
                self.sql(
                    "SELECT count(*) FROM pg_stat_ssl ssl JOIN pg_stat_activity a USING(pid) WHERE a.usename='identity' AND ssl.ssl"
                )
                != "0",
                "issuer database lacks TLS",
            )
            self.check(f"restart-{restart}")
            if restart == 1:
                dump = self.pg(
                    "pg_dump", "-Fc", "--no-owner", "-U", "postgres", "-d", self.dbname
                )
                self.check("revoked", group=False, remove=True)
                databases.journal(self, "revoke")
            self.stop_idp()
        self.send({"phase": "restore-hold"})
        self.dbname = "restored"
        self.empty()
        self.pg(
            "pg_restore",
            "--exit-on-error",
            "--no-owner",
            "--role=identity",
            "-U",
            "postgres",
            "-d",
            self.dbname,
            data=dump,
        )
        self.start_idp("provider-restore")
        databases.isolation(self, POSTGRES)
        databases.journal(self, "zero")
        self.check("reconciled", group=False, remove=True)
        self.stop_idp()


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--socket", type=Path, required=True)
    p.add_argument(
        "--pull",
        action="store_true",
        help="pull the pinned release images before testing",
    )
    p.add_argument(
        "--cost-report",
        type=Path,
        help="write a new JSON file with optional local resource and latency observations",
    )
    args = p.parse_args()
    if args.cost_report:
        require(not args.cost_report.exists(), "cost report destination exists")
    with tempfile.TemporaryDirectory(dir="/tmp") as root:
        lab = Lab(args.socket, Path(root))
        wheels = lab.assets(args.pull)
        if args.cost_report:
            lab.cost = cost.metadata(
                lab, {"rauthy": RAUTHY, "postgres": POSTGRES, "browser": PROBE}
            )
        lab.binary = databases.build()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
            path = str(Path(root) / "actor.sock")
            server.bind(path)
            server.listen(1)
            server.settimeout(30)
            cmd = [
                "dev/cargo",
                "test",
                "--manifest-path",
                "extensions/actors/Cargo.toml",
                "--locked",
                "--features",
                "rauthy-trial",
                "--test",
                "tenants",
                "rauthy::isolated_lifecycle",
                "--",
                "--exact",
            ]
            env = {**os.environ, "LITEK8S_ACTOR_TRIAL_SOCKET": path}
            with subprocess.Popen(cmd, cwd=HERE.parents[3], env=env) as actor:
                try:
                    while actor.poll() is None:
                        if select.select([server], [], [], 1)[0]:
                            lab.peer, _ = server.accept()
                            break
                    else:
                        raise RuntimeError("trial test was not started")
                    with lab.peer:
                        lab.peer.settimeout(30)
                        with lab.peer.makefile("rb") as lab.reply:
                            lab.run(wheels)
                    require(actor.wait(timeout=15) == 0, "actor-side assertions failed")
                finally:
                    lab.cleanup()
        if args.cost_report:
            lab.cost["startupUs"] = lab.startup
            with args.cost_report.open("x") as report:
                json.dump(lab.cost, report, indent=2)
                report.write("\n")
