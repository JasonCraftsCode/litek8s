# Assign oversight of Support

Oversight is off by default. A separate certificate identifies each supervisor on the private management listener. The registration bounds what an owner may propose. Observation and intervention start only after independent review.

## Register the participants

Start with the normal actor site, accepted owners for Support, Stock and Inventory, and an independent reviewer. This example uses `shop-8`, owner `user/mira` and reviewer `user/lee`. The management profile can test enrollment and scoped reads. The trusted HTTP profile also permits a proposal for containment, subject to live workload and source checks. Personal governance, issuer-backed review and multiple required reviewers are outside this profile.

In the TLS identities, give each supervisor its own leaf SHA-256, the site's tenant and role `supervisor`. The allowed machines are `service/watch` and `agent/watch`. A human such as `user/ben` must be a canonical person in the tenant and have an independently verified `verifiedAt`. A custom directory must also list `supervisor` among that person's roles. The owner, reviewer and administrative operator use their own certificates and fresh human assurance. A supervisor cannot approve its assignment. Keep the supervisor's runtime separate from the subject. Give it only its own actor client credentials, with no cluster credentials, shared workspace or host log mount.

Add an `oversight` object in the coordinator configuration. Replace the example revision with the exact measured release digest before deployment.

```json
{
  "oversight": {
    "route": "critical-on-call",
    "supervisors": [
      {
        "id": "service/watch",
        "owner": "user/mira",
        "revision": "sha256:<64 lowercase hex digits>",
        "permissions": ["report", "notify", "pause", "cancel"]
      }
    ]
  }
}
```

Use `human` as the revision for a person. Bind the model or service release for a machine. The registration records an operator pin. It does not attest to the running image. An AI agent may receive only `report` and `notify`. Omitted permissions authorize no response. Every supervisor uses the same controls. Each has a separate assignment revision. Rotating its pin, owner credential, release or response limits invalidates its active assignment and pending review at startup.

## Preview, review and enable

All paths below use `/v1alpha1`. As an owner, reviewer or operator, POST the following body to `/access/preview`. Substitute an integer Unix expiry within the next 24 hours. Use an existing live `run` ID to narrow the grant further, or omit it to cover Support. A caller cannot supply an actor, recipient, threshold or alternate authority.

```json
{
  "change": "proposeOversight",
  "supervisor": "service/watch",
  "revision": 0,
  "reason": "Detect repeated denied stock transfers",
  "mode": "contain",
  "sources": ["logs", "monitoring", "denials"],
  "fields": ["marker", "reason"],
  "permissions": ["report", "notify", "pause", "cancel"],
  "expiresAt": 1900000000,
  "escalationSeconds": 300
}
```

- `observe` permits selected redacted signals and optional reporting. `alert` needs denials and notification permission. `contain` needs monitoring and denials plus an explicit pause or cancellation grant. Neither intervention substitutes for the other. Escalation must be between 30 and 900 seconds.
- The sample finding describes three distinct denied transfers in 60 seconds. Preview does not trigger a response. Review missing signals, selected fields, expiry, response limits and the [component references](../contract/17-notification-route.yaml). A missing tenant binding blocks notification authorization. Verify any separately operated sender and active contacts independently. Preview does not certify delivery or runtime coverage.
- The current Support owner posts the same body to `/actors/support/changes`. This accepts human responsibility and returns a pending digest. A distinct reviewer inspects the pending scope using `{"change":"inspectOversight"}` on that endpoint. Within five minutes, submit `{"change":"reviewOversight","supervisor":"service/watch","revision":0,"digest":"<pending digest>","decision":"approve","reason":"Checked scope and response limits"}`. Use `refuse` to discard a pending proposal. Approval rechecks the active policy, registration, current authority, generation and expiry.
- With the supervisor certificate, POST `{"profile":"oversight"}` to `/access/preview` and read `GET /events`. No actor-wide audit permission or review vote is implied. A grant cannot create a runtime signal or authorize a workload mutation by itself.

## Change or stop access

Use the current assignment revision for every change. Propose narrower settings through the same review. To suspend coverage immediately, the operator or owner posts `{"change":"pauseOversight","supervisor":"service/watch","revision":1,"reason":"Investigating source loss"}` to the changes endpoint. Use `revokeOversight` to remove access and the rollback candidate. Neither action releases a hold. The owner can propose `restoreOversight` with a reason and current revision to reauthorize the previous still-valid scope after a pause or edit. Restoration always requires new independent review. Expiry never clears a hold.

Run `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test tenants oversight::` from the checkout root. These tests exercise private mTLS, all three supervisor kinds and independent grant lifecycles. They do not certify a production image, a signal producer, external delivery or cluster isolation.

## Run a supervisor

The example process needs an assignment for a single run. Include `run` in the proposal, grant the fields `marker` and `reason` and check `bindingDigest` in the preview. The sender and coordinator must use the same plan. To install an alternate plan, include `"routePlan":{"path":"/private/route.yaml","sha256":"<64 hex>"}` inside `oversight` and at the top level of the sender configuration. Hash the raw file bytes. Review affected assignments again after changing a destination or schedule. The sender rejects a publication with a different digest.

Give the container only the executable, configuration, CA and combined mTLS identity of `service/watch`. Run unprivileged, without Kubernetes credentials, application volumes or journal access. Substitute the identifiers from the approved assignment.

```json
{"coordinator":{"url":"https://actors.actors-system.svc:8443","ca":"ca.pem","identity":"watch.pem"},
 "assignment":"<assignment-id>","revision":1,"run":"support-41","generation":1,
 "cancelOnFinding":true,"maxPolls":120}
```

Run `litek8s-actors supervise --config watch.json`. Every poll rechecks the assignment. The supervisor counts distinct transfers over the preceding 60 seconds and cites its evidence. It requests cancellation only when the coordinator confirms an active hold for the same assignment. The `stopping` state still needs a destruction proof. Check the reviewer's inbox for the outcome. After verified cleanup, submit the inbox revision and digest with `resolveOversight` and `verified_cleanup`. For a false alarm the reviewer must verify current workload identity and coverage before using `false_positive`.

The [site verifier](../deploy/verifier.md) accepts administrator-classified signals. Set up the [witness and relays](../AUDIT.md) separately. The process trial runs in CI. For the container variant, prepare a disposable Linux Docker engine without host mounts. Use the pinned Alpine image in the [driver](../tests/site/oversight_containers.py), install build tools, Bash, Python 3 and OpenSSL and copy the checkout into `/src` in the builder. Build the optimized binaries and manifest in `/src` with `dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bins --message-format=json > /tmp/actors-build.jsonl && python3 -IB extensions/actors/tests/site/builds.py < /tmp/actors-build.jsonl > extensions/actors/target/builds.json`. Connect the builder to an internal Docker network only. On the host verify the context, engine name and explicit Unix socket in `DOCKER_HOST`. Run from the repository root.

```sh
python3 -IB extensions/actors/tests/site/oversight_containers.py \
  --engine "$DISPOSABLE_ENGINE" --builder "$BUILDER" --target aarch64-unknown-linux-musl
```

For amd64 use `x86_64-unknown-linux-musl`. The trial checks observations from two workloads, live withdrawal, local delivery and reconstruction after the supervisor stops. It uses real container processes, synthetic policy denials and signed fixture proofs for the cluster.

## Reconstruct an incident offline

Collect the witness pages through the latest relevant cleanup and receipt. Use `litek8s-actors witness --config <witness.json> --export` in the separate witness environment. Give an authorized investigator the protected JSON export and the independently pinned public key. No signing key or live supervisor is needed for the reader.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --bin timeline -- \
  --evidence witness-export.json --tenant shop-8 --public-key "$WITNESS_PUBLIC_KEY_HEX"
```

The reader verifies the signature, tenant, hash chain, grant approvals, source and observation links, distinct transfer windows, held attempt identity and recovery decisions. A malformed or inconsistent export fails. The report omits raw explanations, log payloads and credentials. Each event has a stable digest, a journal position, a reason code and an explanation from a fixed vocabulary.

Check the signed position against the latest independently retained checkpoint. A valid prefix cannot establish that no later evidence exists. The `holds` array distinguishes requested, applied and verified stops. A matching cleanup observation and stop verification can arrive after revocation. Only an independent resolution closes the selected hold. `unresolved` retains missing receipts and pending billing. Historical `gaps` survive resynchronization. A queued notification leaves both delivery and human acknowledgment unverified. Review separate sender evidence for those outcomes. `complete: false` flags uncertainty and never authorizes work or recovery.

The offline tests use disposable signing keys and the journal's actual signal projection. Run `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib timeline::`. They include a refused intervention, skipped notification, independent holds, a missing receipt, a false-positive override, a wrong Pod UID, a gap and deliberately inconsistent signed records.
