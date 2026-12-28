# Optional PostgreSQL journal

[Español](POSTGRES.es.md) · [Migration](migrations/postgres.sql) · [Failure trial](tests/site/postgres_trial.py)

The default SQLite build has no PostgreSQL driver. Build from this package with `../../dev/cargo build --locked --features postgres --bin litek8s-actors`. Use a private primary with durable commits, encrypted backups and its own database for each security boundary. Revoke public connection and schema creation privileges. Keep identity-provider and application roles out. Create two separate login roles named `actors_provision` and `actors_runtime`, without inheritance, ownership or administrative rights. Run the migration as the separate schema owner. Configure PostgreSQL to accept only verified client certificates for the two logins, with a dedicated CA and the role as the certificate CN.

Set these fields on an otherwise complete coordinator configuration. Paths are relative to its file. Keep each client chain and private key together in a restricted PEM bundle. The server certificate must cover the configured DNS name or IP address.

```json
{"database":"@postgres","postgres":{"host":"db.actors.internal","port":5432,
 "database":"actors","user":"actors_runtime","ca":"db-ca.pem",
 "identity":"runtime.pem","writerEpoch":1}}
```

1. Inspect the pinned inputs with `preflight --config site.json`. This verifies the configuration offline. It cannot verify network availability.
2. For a new tenant only, make a separate protected copy using the provisioning role and credential. Run `provision-postgres --config provision.json` once. Remove the provisioning bundle from the site. Never provision a second time to resolve an outage.
3. Start `coordinator --config site.json` with runtime credentials. Confirm the journal and epoch via integrations. A missing tenant, wrong TLS identity, unknown format, connection loss or stale writer prevents access. No local journal is created. Maintain a separate enrollment database and consistent identity revocation on every serving node. Optional local capture is incompatible with this backend.

Each transaction reconstructs one tenant's in-memory SQLite state from PostgreSQL. Publication compares the original version, digest and epoch atomically. The caller gets a send right only on confirmed success. On failure query the original request and reconcile with the provider. Never allocate a replacement key. Replacing the complete row limits this trial to **32 MiB per tenant**. Monitor `octet_length(payload)` and suspend new work well before that limit so reconciliation retains headroom.

Before a planned replacement, drain writers, fence their network and credentials, verify the final durable position and promote only an up-to-date copy. The schema owner advances the epoch for every affected tenant before admitting the new writers. A stale backup or two independently writable primaries can lose revocations and duplicate effects. Keep the site locked until independent history proves completeness. The SQLite custody commands do not recover this database. Automatic failover and multi-site availability remain unqualified.

## Disposable verification

Use PostgreSQL 16 or 17 with TLS support, Python 3.12 and OpenSSL 3 as a non-root user. Set `PG_BIN` to its binary directory. On Linux insert the musl target between `target` and `debug`.

```sh
../../dev/cargo build --locked --features postgres --bin litek8s-actors --example postgres-trial
python3 -B tests/site/postgres_trial.py --pg-bin "$PG_BIN" target/debug/litek8s-actors target/debug/examples/postgres-trial
```

The script creates its own temporary primary, role certificates and verified physical copy. It races claims against the last budget, drops an encrypted commit reply, interrupts a writer at publication, restores the copy and tests bad credentials, versions and digests. It never uses a configured database connection.
