# Require one signed review for a West stock read

This optional trial adds a machine decision to an independently approved human launch. With `stockReview` omitted, ordinary launch and read checks remain in force. Enabling it restricts lookup launches to the single synthetic case below. The decision cannot launch work, satisfy a human vote, approve exceptions, authorize writes or waive a denial. The Job and connector still need their normal credentials and current Pod management proof.

## Enroll the reviewer

Use the `trusted-http` profile in `shop-8` with accepted Support, Stock and Inventory owners. [Assign oversight](OVERSIGHT.md) to `service/watch` for this run or all of Support. Include both `monitoring` and `denials`. The reviewer is a separate service. Its accountable human must be the current canonical Stock owner with an enrolled owner certificate, distinct from the Support owner, requester and launch reviewer.

Add the following to the coordinator configuration. Supply a dedicated Ed25519 public key as 64 hex digits. The audit, departure and retirement keys are ineligible. Keep the private key outside the site and its workloads. Create `stock-decisions.json` beside the coordinator configuration with initial contents `{}`. Keep it separate from the verifier's Pod evidence file. Allow only the reviewer to publish it, using atomic replacement. Supply a regular file of at most 128 KiB with no duplicate JSON keys.

```json
{
  "stockReview": {
    "reviewer": "service/stock-review",
    "owner": "user/sam",
    "publicKey": "<64 hex digits>",
    "decisionsFile": "stock-decisions.json"
  }
}
```

Review the rule, public key, limits and approved input in the launch intent before approving it. Removing this configuration or changing the key cannot bypass review for that launch. A new launch needs a new decision.

## Publish the exact decision

Independently verify the launch, request, current authority, placement and healthy observation before signing. The following file is illustrative. Replace the placeholders and sample values with those for the active attempt. Keep the original request key. Use Unix seconds for times. Sign the UTF-8 JSON Canonicalization Scheme (JCS) encoding of the array `["litek8s-actors/stock-review/v1", statement]` with Ed25519. Use the statement object as the second element.

```json
{
  "<attempt>": {
    "statement": {
      "decision": "approve", "rule": "west-stock-totals@1",
      "reviewer": "service/stock-review", "owner": "user/sam",
      "tenant": "shop-8", "actor": "agent/support", "initiator": "user/ana",
      "runId": "<run>", "requestRevision": 2, "requestDigest": "<approved launch digest>",
      "request": {
        "action": "inventory.lookup@1", "requestKey": "<request key>",
        "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
        "arguments": {"sku": "SKU-42", "quantity": 1},
        "purpose": {"id": "fulfil-R-17", "revision": 1}
      },
      "destination": "service/inventory",
      "fields": ["order", "revision", "sku", "warehouse", "available"],
      "maximumReads": 1, "maximumMicros": 0,
      "policyRevision": 27, "authorityDigest": "<SHA-256 hex of JCS launch.intent.authority>",
      "generation": 1, "attempt": "<attempt>", "attemptGeneration": 1,
      "podUid": "<Pod UID>", "grantRevision": 4, "healthEvidence": "<observation eventId>",
      "issuedAt": 1900000000, "expiresAt": 1900000010
    },
    "signature": "<128 hex digits>"
  }
}
```

Use the launch revision after human approval and its digest. The `request` must equal the launch's `approvedInput`. Use the writer generation, the actual attempt generation and the current Pod grant revision. The latest monitoring observation on the current watch assignment must be `workerHealthy` from `service/verifier` for the same attempt, Pod and grant, after any resynchronization. Use its projected event ID. It must be at most 30 seconds old at use and precede or coincide with issuance. The signed decision expires within 30 seconds of issuance and by the earliest of the launch, workload and watch deadlines.

## Refusal and recovery

- An invalid profile, missing owner or watch registration, unusable key, malformed file or shared verifier file blocks startup. At read time, missing or changed fields, a bad signature, expiration and unavailable or mismatched evidence fail closed. A signed refusal grants no rights.
- The coordinator checks current authority, human approval, coverage, assignment, active Pod and operation again before recording the catalog read. A suspended site, stale policy, changed target, cancelled work, revoked grant, source gap or hold prevents approval. Any previous finding, advisory, hold or adverse marker on this attempt also bars automatic review. Resolve incidents with the normal human procedure and start a fresh attempt.
- A failed machine check returns 403 with `stockReviewRefused` and reason `stock_review_unverified` in the journal. Earlier transport, workload or policy checks can refuse the request before machine review. The service retains its normal unavailability errors.
- On success, the journal commits `stockReview` (rule, signed statement digest, request and operation bindings), the catalog source and `stockRead` together. A rollback leaves no authorization. Once committed, a second use is refused even after a restart or lost reply. The connector can return only the five listed stock fields. There is no effect claim, charge or receipt.

Run `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib stock_review::` from the checkout. The tests use a temporary signer, synthetic workload observations and a real local journal. They exercise the verifier and read boundary. Deployment of a separate signing service, evidence delivery to it and a live cluster trial remain operator work.
