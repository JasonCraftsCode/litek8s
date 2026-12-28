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
