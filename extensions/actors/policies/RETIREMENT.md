# Retire one local SQLite tenant

[Español](RETIREMENT.es.md) · [Enrollment](GOVERNANCE.md) · [Offline command tests](../tests/retirement.rs) · [Live listener test](../tests/tenants.rs)

Retirement permanently disables this tenant ID in this journal. It removes the tenant's mutable records and keeps a locked tombstone and the essential audit chain. It is a **logical deletion**. Other tenants retain their data even if they share operation IDs, request keys or display names. This command cannot retire PostgreSQL tenants or erase an external provider.

## Set up independent custody

Before first startup of a new tenant, set `retirementKey` in its coordinator configuration to the 32-byte Ed25519 public key in hex. Keep the private key outside the coordinator and its backup domain. Use a distinct key from `auditKey` and `departureKey`. The first enrollment records the public key and a random enrollment ID in the tenant's first audit event. A restart cannot add, replace or remove this pin. A legacy tenant without an enrolled custodian is ineligible. Preflight reports `retirementEnabled` from configuration. Use the offline status command to check the actual journal.

## Drain, review and apply

1. Revoke new work. Submit `{"change":"suspend","revision":N}` through `POST /v1alpha1/actors/support/changes` with the current ownership revision and the authorized operator or assigned owner. Finish all Job cleanup, resolve outstanding requests and reconcile holds and receipts. Stop that tenant's listeners and writers. Leave neighboring tenants and shared routes intact.
2. Use a protected operator directory and an existing dedicated actor journal. Inspect the tenant and request a plan.

   ```sh
   litek8s-actors retirement status --journal "$JOURNAL" --tenant "$TENANT"
   litek8s-actors retirement plan --journal "$JOURNAL" --tenant "$TENANT" > plan.json
   ```

   A live, unsuspended tenant or a locked recovery copy cannot be retired. Planning also refuses unresolved operations, uncleaned Jobs, active child reservations, balances, receipts, child accounting and audited financial history, including settled work. Keep such records in custody. Never delete ledger or audit rows to make a plan pass.

3. Have the independent custodian review `request` in the plan against the live tenant and the evidence under its control. Check the tenant, enrollment ID, generation, authority digest, audit head and position, row counts, row digest and validity window. Recompute the canonical JSON (JCS) of the array `["litek8s/actors/retire-sqlite-tenant/v1", request]` and confirm its UTF-8 bytes match the decoded `signingInput` string. Sign those exact bytes with Ed25519, without a newline. The returned `authorization.json` must contain only `request` unchanged and `signature`, the detached 64-byte signature in hex. [The test signer](../tests/retirement.rs) demonstrates this protocol with disposable keys.
4. Apply within five minutes of planning. Any change to the signed state requires a new review. After a lost response, check status before taking any further action.

   ```sh
   litek8s-actors retirement apply --journal "$JOURNAL" --tenant "$TENANT" --authorization authorization.json
   litek8s-actors retirement status --journal "$JOURNAL" --tenant "$TENANT"
   ```

The writer lock covers verification, the final audit event, removal of scoped rows, the generation advance and the tombstone. Status verifies the retained signature, audit continuity, final event and absence of live rows. A stale listener cannot issue or redeem an invitation, serve the MCP catalog or access operations for the retired tenant. Reusing the same signed authorization fails.

## Complete the separate custody work

Record the final audit position and digest outside the journal. The retained chain can contain human identifiers, approvals and accounting evidence. Limit access and apply the approved retention policy. The status report keeps `physicalErasureVerified` false and lists `pendingCustody`. Review each applicable item independently.

- Revoke enrollment records, client certificates, issuer grants, provider accounts, runner credentials, RBAC and dedicated routes.
- Address capture vaults, encryption keys, independent evidence stores, billing copies, replicas and backups under their own policies. An old backup predating retirement does not contain the tombstone. Fence old copies and verify the current revocation record before any restore.
- Apply the site's storage sanitization policy to SQLite pages, WAL files and underlying media. Do not destroy shared files or keys that other tenants still need.

Run the isolated checks with `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test retirement --test tenants`.
