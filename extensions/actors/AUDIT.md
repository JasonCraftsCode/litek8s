# Evidence, acknowledgment and retention

[Español](AUDIT.es.md) · [Deployment](deploy/README.md) · [Failure tests](tests/common/witness.rs)

Essential evidence is always active. The coordinator links events by tenant, position and digest. The event feed retains decisions, revisions, balances and receipt references. Governance changes retain digests of free-form reasons and policy replacements. Keep the journal, identity database, inventory history, evidence mirror and keys on protected storage. Preserve the essential history while replay, settlement or recovery depends on it.

## Independent witness

On the coordinator, configure `auditKey` with the hex Ed25519 public key. Pin a separate mTLS client as `service/auditor` with role `auditor`. This enables evidence reads and acknowledgment of reservations only. Enrollment pins the public key to this journal. Removing or substituting it on restart fails. Use a separately administered machine for the mirror. Only that machine has the dedicated 32-byte signing seed, encoded as 64 hexadecimal digits in a restricted file. Its configuration looks like this.

```json
{"tenant":"shop-8","database":"mirror.db","signingKey":"witness.hex",
 "coordinator":{"url":"https://coordinator.actors-system.svc:8443","ca":"actor-ca.pem","identity":"auditor.pem"}}
```

Run `litek8s-actors witness --config witness.json` repeatedly under the custodian's supervisor. A cycle reads up to 256 entries, checks the chain from the previous signed position, commits its checkpoint and outbound queue, then posts acknowledgments. An interruption retries only outstanding evidence delivery. Monitor the checkpoint lag, failures and stale acknowledgments. Schedule cycles comfortably within the five-minute review window. Use `--export` for an offline check and export of the local chain. Protect exports like the mirror.

The worker waits for that independent signature before submitting its continuation. The coordinator rechecks the live attempt, authority, review and holds inside the issue transaction. Absent signatures leave no send permission. Cancellation or expiry can release an unissued reservation. Once issued, a missing reply requires provider reconciliation. A signed prefix alone cannot prove the absence of a later event or authorize failover. Keep the final recovery checkpoint in independent custody.

Derive the public key on the witness host with `litek8s-actors witness-key --signing-key witness.hex`. The only output field is `publicKey`. Verify it independently before enrolling it on the coordinator.

## Optional capture

Configure a separate, private database and a dedicated random AES-256 key encoded as 64 hexadecimal digits. Add a `capture` object to the coordinator configuration. The inventory trial admits exactly the following scope, with a choice of West or East, selected subject, readers, direction and retention up to 30 days.

```json
{"database":"private/captures.db","encryptionKey":"private/capture.hex",
 "policy":{"tenant":"shop-8","level":"forensic","purpose":"inventoryDispute",
 "readers":["user/lee"],"retentionSeconds":3600,"required":true,"subject":"user/ana",
 "order":"R-17","sku":"SKU-42","warehouse":"West","inputs":true,"outputs":true}}
```

The policy is part of the proposal digest. The reviewer sees the scope before approving. Detailed mode (`detailed`) records action, phase, revision and status. Forensic mode adds the reviewed order, warehouse, SKU and quantity on input, then settled units and cost on output. The only accepted purpose on the proposal is `fulfil-R-17`. The projector never copies raw payloads, request keys, credentials, model reasoning or free text into the vault. AES-GCM binds each entry to the policy, operation, intent, reference and expiry. Only opaque references and access events go into the journal.

A required input capture failure blocks issuance. Optional omissions generate events. A failure to retain output cannot reverse a provider effect or prevent settlement. Read through `GET /v1alpha1/operations/{id}/evidence` with a named, current owner or reviewer and fresh assurance. Access expires at the deadline. Purging runs on journal use and every five seconds while enabled. Keep cleanup active through retirement and expire backup copies separately. Never reuse the key for another tenant, journal, signing or backup. Verify the [two-tenant, redaction and expiry tests](src/store/capture.rs) before enabling the profile.

## Relay a signed export

Use `litek8s-actors witness --config witness.json --export > snapshot.json` under the custodian's account. Transfer the complete signed history to a restricted relay. It needs only the public witness key. Configure a distinct database, TLS credential and private destination for each tenant and channel.

```json
{"tenant":"shop-8","channel":"billing","database":"usage-outbox.db",
 "witnessKey":"<64 hex digits>","destination":{"url":"https://billing.internal",
 "ca":"billing-ca.pem","identity":"usage-client.pem"}}
```

Run `litek8s-actors relay --config usage.json --evidence snapshot.json`. Each cycle verifies up to 16 MiB of complete history and attempts up to 64 pending deliveries. The database pins the tenant, channel, destination origin, trust roots, client leaf and public witness key. A fork, rollback, altered binding or redirect fails. Drain the old destination and reconcile receipts before a deliberate cutover. Protect the database and snapshot as audit evidence.

The `billing` channel posts final inventory units and integer millionths to `/v1alpha1/billing/usage`. A separate `inbox` channel posts only a change hint and tenant to `/v1alpha1/inbox/changed`. Fetch current authorized requests again before showing details. Neither channel accepts a destination from a task or grants review rights. The receiver must atomically deduplicate `deliveryId`, reject a changed `digest` and return HTTP 200 with exactly `{"deliveryId":"…","digest":"…","accepted":true}`. A lost reply repeats the same delivery. Retain the deduplication record through the replay window. See the [receiver trial](tests/common/relay.rs).

### Oversight and coverage notices

Use distinct databases and client certificates for two channels into the [private sender](NOTIFICATIONS.md). The `oversight` channel publishes authorized incident openings and resolutions as `oversight.incident`. The `health` channel publishes changes and expiry of monitoring permissions, coverage loss, restoration and overdue reviews as `actors.alert` to an independent responder. The sender selects the destination from the certificate and approved plan. The relay omits workload details, log text and contact information.

```json
{"tenant":"shop-8","channel":"oversight","database":"incidents.db",
 "witnessKey":"<64 hex digits>","destination":{"url":"https://127.0.0.1:19447",
 "ca":"sender-ca.pem","identity":"oversight-publisher.pem"}}
```

The relay posts to `/v1/events` and stores the returned `deliveryRef` in its `receipts` table. This receipt establishes sender acceptance. Check the sender history separately for delivery and human acknowledgment. Failed publications remain pending. Schedule witness and relay cycles more frequently than the shortest review deadline and monitor their lag externally. The next witness read or authorized inbox check detects overdue reviews. Pending alerts and acknowledgments never lift a hold.

## Restore the SQLite journal

Use the offline commands below only with the synthetic provider. Protect the backup, live directory, inventory ledger and final checkpoint under separate custody. Use a dedicated independent Ed25519 signing seed and public key, each a file of 64 hexadecimal digits. The current authority file is a trusted, independently collected [Authority](src/domain/mod.rs) object. An old journal cannot supply it.

```sh
umask 077
litek8s-actors custody snapshot --journal "$SOURCE" --output "$BACKUP"
# Before cutover, stop dispatch, drain workers and verify the source and provider generation.
litek8s-actors custody seal --tenant "$TENANT" --generation "$GENERATION" --journal "$SOURCE" \
  --inventory "$INVENTORY" --custody "$CUSTODY" --signing-key "$SEED"
litek8s-actors custody recover --tenant "$TENANT" --backup "$BACKUP" --inventory "$INVENTORY" \
  --custody "$CUSTODY" --public-key "$PUBLIC" --live-authority "$CURRENT"
```

The snapshot locks all tenants in a new file. **Sealing retires the drained source** and advances the fence. Recovery modifies the locked backup. Keep a protected original. Verify the resulting generation, balances, lost-reply reconciliation and revocations before separately reenabling dispatch. On any gap retain the lock and restore independent evidence. See the [process interruption tests](tests/boundaries.rs) and [PostgreSQL limits](POSTGRES.md).
