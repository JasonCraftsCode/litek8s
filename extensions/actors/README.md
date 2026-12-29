# litek8s-actors

[Español](README.es.md) · [Spec 17](../../docs/specs/17-actor-extensions.md) · [Qualification record](../../docs/spec17-qualification.md) · [OpenAPI](contract/openapi.json)

[Governance](policies/GOVERNANCE.md) · [Evidence](AUDIT.md) · [Agentgateway](gateway/README.md) · [Development pilot](PILOT.md) · [Notifications](NOTIFICATIONS.md)

[TLS](policies/TLS.md) · [Issuer](policies/ISSUER.md) · [Rauthy trial](trials/identity/README.md) · [PostgreSQL](POSTGRES.md) · [Tenant retirement](policies/RETIREMENT.md)

This Rust 2024 package has its own workspace, dependency lock, migrations, tests and image. It implements the synthetic `shop-8` trial. No changes to the Kubernetes binary or credentials from an existing cluster are needed for rehearsal. Production execution and real development work remain unqualified. The installed `trusted-http` profile adds two Pods. [Agentgateway](gateway/README.md) authenticates workers. A single coordinator reconciles Jobs, verifies worker identity, checks approvals and calls inventory. The [native site server](site-server/README.md) hosts the independent verifier. Inventory represents a separate application. Each worker runs in its own temporary Job.

The [review profile](deploy/review.md) connects Rig, Pi or [managed Goose](deploy/skills.md) to a private scripted model. The worker can read approved files, propose a change and request a test. The [offline handoff](deploy/review-export.md) requires separate approval. See the [timeline](deploy/review-timeline.md) and [trial results](../../bench/results/2026-12-28-spec17-connected/README.md).

## Run a disposable trial

From the repository root, with Rust 1.99, a native compiler, Python with TLS 1.3 support and OpenSSL available, run the following. On Linux use the matching musl target and compiler. These are functional checks. Use the [optimized builds and verification steps](deploy/README.md#check-and-reverse) for all memory and performance measurements.

```sh
dev/cargo build --locked --manifest-path extensions/actors/Cargo.toml
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- contract
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- rehearse
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --example policy-shadow
extensions/actors/ci/check.sh
```

The last script also runs formatting, Clippy, deployment checks and a [standalone management trial](tests/site/management.py). It uses Cargo directly so it can run after a repository split. Set `CARGO_BUILD_TARGET` and the matching compiler variables to test a specific target. Rehearsal needs a writable temporary directory. The site trial creates private files, uses loopback only and destroys its own processes and state.

- `contract` checks the case manifest and schema hashes. `rehearse` runs all 52 cases with each native policy engine, then the scripted harness cases and development pilot. A missing case or different result fails the command.
- `policy-shadow` compares decisions and reasons across the two local catalogs, then checks a rollback revision. See [policy enrollment](policies/README.md) for custom catalogs and a separately authenticated external check.
- The [process trial](tests/site/management.py) starts Cedar management with an empty kubeconfig. It enrolls Mira, registers three actors, proposes through MCP as Ana, rejects self-approval and accepts Lee's API review. It interrupts the process, rejects a mismatched TLS key, rotates Lee's certificate and verifies persistent cancellation after another restart. Ren accepts a planned handoff of Support after that restart. Mira retains ownership of the other services.

## Start a private coordinator

Use the [deployment guide](deploy/README.md) to prepare separate transport and service settings. For management the latter can be as small as this file. Relative paths resolve from the containing configuration file.

```json
{"tenant":"shop-8","profile":"management","engine":"cel","tlsConfig":"tls.json","database":"journal.db"}
```

Run `litek8s-actors preflight --config config.json` and then `litek8s-actors coordinator --config config.json` using the coordinator file above. The renderer takes a separate site plan. Preflight validates configuration, credentials and the selected policy. It can read capabilities from an explicitly configured policy service. It does not create the journal or prove host enforcement. Compare the report with the operator's `GET /v1alpha1/integrations` result. That response also contains current ownership and lock state.

1. Pin distinct operator, owner, requester and reviewer leaves in the actor trust domain. Use `user/mira`, `user/ana` and `user/lee` for the three human roles. Set `verifiedAt` only from independent assurance. Sensitive reviews require it to be less than five minutes old. The operator issues a single-use invitation and the owner accepts through a separate connection. The invitation alone assigns no business permissions.
2. The operator proposes ownership for `agent/support`, `service/stock` and `service/inventory`. The human accepts each revision. Follow the exact [API and MCP sequence](tests/transport.rs). MCP accepts only the configured origins and exposes `access_preview`, `operation_propose`, `request_get` and `operation_get` according to role. Use the HTTPS API for human decisions.
3. Use one proposal key across retries. Review the exact digest and revision, destination, sources, payer, cost ceiling and cumulative holds. Correcting a request or sponsoring an eligible exception changes the digest. Pat can sponsor the East exception but cannot approve it too. Management approval never launches a Job or sends a provider request.
4. Enable execution with the [combined deployment](deploy/README.md). The coordinator gains the scoped Job credential and two inventory identities. Its modules share memory and the journal. Compromising that process exposes those authorities. Keep the verifier keys and host inspection outside both Pods. Verify admission and network controls before allowing dispatch.
5. An uncertain write retains its holds. Authenticate as `service/recovery` on the coordinator management listener and send `POST /v1alpha1/operations/{id}/close` with the original operation ID and `{"revision":1}` using the current revision. A missing lookup never releases funds. Inspect the receipt, balances and audit cursor. See [recovery](src/store/recovery.rs) for signed evidence, fencing and locked restores.

## Assign limited oversight

Use the [oversight guide](policies/OVERSIGHT.md) to register a human, service or advisory agent, preview the assignment and obtain independent approval. Only the verifier submits classified signals to the internal `POST /v1alpha1/events` endpoint. A supervisor reads its redacted feed with `GET /v1alpha1/events`, cites a visible event in `oversight.report@1` and needs separate cancellation permission for the held run. The owner and reviewer can inspect `incidents` in `GET /v1alpha1/requests`. A fresh independent reviewer resolves an episode with `resolveOversight` after checking the evidence. Neither an [on-call acknowledgment](NOTIFICATIONS.md) nor revocation of the supervisor releases a hold.

## Require more than one reviewer

For an organizational journal, set `"reviewQuorum":2` in the site configuration **before first start**. Enroll distinct eligible reviewer identities in the TLS configuration. The supported range is 1–16, limited by the available reviewers. Omitting the setting keeps the single independent reviewer default. Personal governance uses its own confirmation rules. Restarting with a different threshold fails closed.

Each reviewer fetches the current request and submits a separate decision against its exact revision and digest. Poll the request for `independentVotes` and `reviewQuorum`. It stays pending until the last vote. A second login for the same person cannot add a vote. The coordinator checks the entire set again before issue. The [independent witness](AUDIT.md) checks the recorded digests, identities, threshold and expiry before signing a hold. Only the coordinator has the live directory and policy.

## Use the private protocols

- The management endpoint is `POST /mcp`. It accepts the existing 2025-06-18 and 2025-11-25 bindings and [sessionless 2026-07-28 requests](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http). For the latter, use `server/discover`, then send `MCP-Protocol-Version`, `MCP-Method`, the matching `MCP-Name` for named calls, and accept both JSON and event streams. Bind the protocol version, client information and capabilities in every request's `params._meta`. The [transport test](tests/transport.rs) builds the exact envelopes. Keep the [downstream tool route](gateway/README.md) disabled unless the site explicitly enables `executionMcp` for both Pods.
- To enable the private [A2A 1.0](https://a2a-protocol.org/v1.0.0/specification/) review inbox, add `"a2a":{"authority":"127.0.0.1:8443","requesters":["user/ana"]}` to the management TLS configuration. Substitute an exact allowed host and pinned requester. The profile requires client certificates and is incompatible with issuer mode. Use `GET /v1alpha1/a2a/card` and `POST /v1alpha1/a2a` with `A2A-Version: 1.0` on POST. The [management trial](tests/site/management.py) demonstrates `SendMessage`, `ListTasks` for pending requests, `GetTask` and `CancelTask`. Use the proposal key as the message ID and retain the returned task and context IDs together. Review completion alone says nothing about execution. Only a matching receipt confirms an effect. Arbitrary messages, streaming and votes through A2A are disabled.

### Optional A2A review callbacks

With the standard management TLS profile, an administrator can add the following `callback` inside `a2a`. The identity PEM holds a separate notifier certificate and key. The receiver must check that client identity. Use a canonical HTTPS origin with no path in the administrator configuration.

```json
{"tenant":"shop-8","subject":"user/ana","destination":{"url":"https://127.0.0.1:9444","ca":"receiver-ca.pem","identity":"notifier.pem"}}
```

Check `capabilities.pushNotifications` on the caller's private card. The optional [A2A 1.0 JSON-RPC methods](https://a2a-protocol.org/v1.0.0/specification/) use the same authenticated endpoint. This profile restricts [configuration fields](https://raw.githubusercontent.com/a2aproject/A2A/v1.0.0/specification/a2a.proto) to the following combinations.

| Method | Example `params` |
| --- | --- |
| `CreateTaskPushNotificationConfig` | `{"taskId":"review-41","url":"https://127.0.0.1:9444/v1alpha1/a2a/notifications"}` |
| `ListTaskPushNotificationConfigs` | `{"taskId":"review-41"}` |
| `GetTaskPushNotificationConfig` and `DeleteTaskPushNotificationConfig` | `{"taskId":"review-41","id":"<returned configuration ID>"}` |

Subscribe during pending review. The URL must exactly match the enrolled origin and fixed path. The service permits one subscription per task and up to 32 for this binding. It rejects caller-supplied tokens and redirects. A subscription expires with the operation. The [callback test](tests/site/callback.py) verifies restart, revocation and the minimal `application/a2a+json` status update. Deduplicate on `statusUpdate.metadata.deliveryId` and use `GetTask` for current status. These hints are independent of [on-call notifications](NOTIFICATIONS.md).

## Transfer Support and reserve children

Use `POST /v1alpha1/actors/support/changes` with the current `ownershipRevision` from integrations. Follow [the process trial](tests/site/management.py) and the exact [request shapes](contract/openapi.json). An enrolled owner nominates another human with a deadline up to 24 hours away. With `planned`, the nominee's own acceptance commits the transfer. With `confirmedDeparture`, acceptance only arms the plan. Both parties can withdraw it before transfer. Supply recent human assurance separately for each participant.

To test confirmed departure, configure the coordinator's `departureKey` with the hex Ed25519 public key of an independent directory. The operator submits a signed, canonical JSON statement less than one minute old, scoped to this owner, actor, tenant and ownership revision. A missing or invalid statement cannot trigger a transfer. A verified departure without an eligible, preaccepted successor suspends work. Do not place the signing key in the coordinator or the worker.

Child reservations are disabled by default. On a new management journal, add `"childRights":["child.create","child.allocate","child.retire"]` to the site configuration to reproduce [the trial](tests/site/management.py). Pin separate service credentials for `agent/support` and the recovery verifier. Supply a named reviewer as well. These rights are pinned on first enrollment and cannot be changed by restarting with another configuration. The [coordinator](src/coordinator/children.rs) lists additional supported rights. None gives a child execution or provider access.

Use the same Support changes route. The current owner posts `acceptChildTemplate` with the ownership revision and full template. A reviewer calls `inspectChildTemplate`, checks the terms and payer, then sends `reviewChildTemplate` with the exact template revision and digest. The authenticated parent uses `childCommand` with that revision and a new request key per change. Reuse the key for a retry. The [journal](src/store/children.rs) limits all descendants, including replacements. Only the recovery identity can submit `settleChild` after retirement or expiry, using a verified terminal usage report. An uncertain charge remains held.

Migration to journal schema 2 preserves earlier reservations. Back up the journal before opening it with this build. Older binaries reject schema 2. Never reset the version or reopen an old backup for writes without [fencing and reconciliation](src/store/recovery.rs).

## Packaging

The [workflow](../../.github/workflows/actors.yml) tests the independent package. Manual and matching version-tag builds package static Linux binaries, checksums and saved scratch images. The [Dockerfile](Dockerfile) expects `dist/litek8s-actors-linux-amd64` or `dist/litek8s-actors-linux-arm64`. No release is published by a local build. A trusted Job uses a separately pinned image with its immutable synthetic task and public gateway CA. Build the [native site server](site-server/README.md) separately and pin the verified Agentgateway image as `gatewayImage`. For measurements use only optimized release artifacts with [build evidence](deploy/README.md).

For an `actors-v` version tag, the workflow signs the build provenance of both Linux artifact sets after the test matrix passes. Manual builds and local copies are unsigned. Download one architecture's complete artifact into an empty, operator-controlled directory. Obtain the approved repository, tag and full source commit independently of that download. Use a trusted copy of the [release verifier](ci/verify_release.py) with GitHub CLI attestation support before loading the archive or executing any artifact.

```sh
python3 -IB ci/verify_release.py "$STAGED_ARTIFACTS" --architecture arm64 \
  --repository "$TRUSTED_REPOSITORY" --tag "$APPROVED_TAG" --commit "$APPROVED_COMMIT"
```

Use `amd64` for x86_64. Repeat verification after a trust change, including for cached bytes. Keep the directory private and unchanged between verification and use. The check covers the saved archive. A registry copy still needs the site's independently approved image digest and workload grant. Publication and deployment are separate operator decisions.
