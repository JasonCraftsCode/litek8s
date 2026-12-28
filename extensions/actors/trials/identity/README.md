# Rauthy identity and storage trial

[Español](README.es.md) · [Issuer configuration](../../policies/ISSUER.md) · [Spec 17a](../../../../docs/specs/17a-actor-implementation.md#rauthy-integration-tests)

**Partial qualification only.** Password and resident passkey sign-in work on this fixture. The passkey token reports `amr: ["mfa"]` and no `acr`. This cannot establish the required WebAuthn assurance for sensitive approvals. The actor API rejects both this reviewer token and machine credentials. Do not relax the check or enable issuer-backed approval on that evidence.

## Run on a disposable Docker VM

Use a Unix host with Python 3.9 or later, Docker CLI and the repository's Rust development environment. Set `DISPOSABLE_DOCKER_SOCKET` to the absolute path of a new, empty Docker engine's Unix socket, without a URL scheme. Check the context and socket first. Do not use a personal, shared or cluster daemon. Run from the repository root.

```sh
python3 extensions/actors/trials/identity/lab.py --socket "$DISPOSABLE_DOCKER_SOCKET" --pull
```

The launcher uses an empty Docker configuration, refuses engines containing any containers, and builds the actor test with `dev/cargo`. Omit `--pull` only when all pinned images are present. A separate, uncredentialed container downloads [hash-pinned wheels](wheels.txt) from PyPI on each run. The browser, issuer and PostgreSQL then share a network namespace with loopback only. No container publishes ports or mounts host files. The test creates its own users, resident software authenticator, keys, databases and certificates. The actor service listens on host loopback with independent mTLS. A private Unix socket carries temporary access tokens to the Rust test. Discard the VM after use, especially after an interrupted trial.

## What the test checks

- The browser uses authorization code with S256 PKCE and separate actor and Kubernetes clients. It requests distinct resources for the API and MCP. The test checks exact audiences, rejects substitutions and token swaps, rejects ID tokens and machine impersonation, and proposes the same operation through both transports. Scope names use `scopeFormat: "colon"`. The actor listener requires [hybrid TLS](../../policies/TLS.md). API and MCP responses report X25519MLKEM768. The issuer and database hops need separate transport qualification.
- An isolated issuer publishes mixed signing keys and rotates them. The actor API and MCP both reject real ML-DSA-44 access tokens and oversized headers. The fixture verifies the supported RS256 route still works. It never enables post-quantum verification or generates keys on a shared issuer.
- A stopped Hiqlite node supplies a SQLite backup including committed WAL pages. The fixture checks integrity, preserves the local node data for the pinned release's [schema version check](https://github.com/sebadob/rauthy/blob/v0.38.5/src/data/src/migration/db_migrate.rs#L105-L124), and migrates once into an empty PostgreSQL database. It then recreates the service twice without `MIGRATE_DB_FROM`. [Rauthy's migration guide](https://sebadob.github.io/rauthy/config/db_migration.html) explains the risk of overwriting the target. Never reuse this fixture configuration for an existing database.
- The original SQLite actor journal stays online. Sign-in, service credentials, group removal, issuer, subject, client mappings, human ownership and operation identity are checked across the transition. A provider-only restore from a pre-revocation PostgreSQL dump must leave dependent access blocked until revocations are reconciled. Missing and replayed feeds fail. The pending operation stays cancelled.
- An independent PostgreSQL actor journal exercises the [actual schema](../../migrations/postgres.sql) and separate mTLS provisioning and runtime roles through a temporary loopback relay carrying encrypted records. Both roles must fail to connect to the identity database and its restored copy. The identity role must fail to connect to the actor database. Separate test approvals in this journal remain unusable after suspension and provider restore.

## Recorded scope

The local run used a macOS arm64 actor host, Linux arm64 containers and Docker 29.5.2. [The launcher](lab.py) pins all OCI images by digest. The issuer was [Rauthy 0.38.5](https://github.com/sebadob/rauthy/releases/tag/v0.38.5) at `ghcr.io/sebadob/rauthy@sha256:21d2ecaa95c5dc47f40182d427ae3c3fb8645e0241cbf9833f904e5cd529f423`, with Hiqlite 0.17.0 from the [release lockfile](https://github.com/sebadob/rauthy/blob/v0.38.5/Cargo.lock). The second backend was PostgreSQL 17.12 at `postgres@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325`. Chromium used Playwright 1.55.0.

Managed PostgreSQL, amd64, production snapshot publication, a second live issuer, external gateways, and the Kubernetes authentication chain including fallback webhooks still require independent tests. The Kubernetes client here verifies issuer separation only. Brokered login, token exchange and downstream delegation remain disabled. Combined-audience rejection and successful high-assurance review use the separate signed-fixture tests in [tenants/issuer.rs](../../tests/tenants/issuer.rs). No approval from the live provider qualified for reuse.

## Measure the optional issuer separately

Add `--cost-report /absolute/new/report.json` to the trial command to measure the optional services. The output path must be unused. The run requires Linux cgroup v2 inside the disposable engine and permission to read the service processes' memory counters. A separate read-only sampler joins only the measured container's PID namespace as the service UID and GID with no capabilities or network. A missing counter or failed assertion fails the run. The report contains no credentials.

After functional warm-up, each backend runs 20 sequential client credentials requests, 20 password sign-ins and 20 resident passkey sign-ins. Each browser flow uses a fresh page and session. Latency includes page creation, sign-in, loopback TLS, callback, PKCE redemption and claim checks. It excludes launching Chromium. Each client credential request opens a fresh verified TLS connection. The sample checks the token type, subject where applicable and exact API audience. These timings stop before the actor API. The functional test exercises signature verification and authorization separately.

The report gives raw latencies and nearest-rank p95 in microseconds. CPU is the service cgroup's usage over each workload interval, including background work, divided by successful requests for the per-request figure. The idle and post-load samples follow a two-second pause. PSS sums the named service processes. Peak memory is the cgroup lifetime high-water mark at sampling, including startup and any earlier work. PostgreSQL shares its server with the separate actor-journal exercise. The database runs throughout the PostgreSQL phase. Startup spans container start through the first observed successful OIDC discovery or PostgreSQL readiness check, including polling delays. Image download, compilation and container creation are excluded. Refresh and external fine-grained decision flows are disabled in these client registrations.
