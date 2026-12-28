# Spec 17 · Actor extension qualification

[Español](es/spec17-qualification.md) · [Implementation plan](specs/17a-actor-implementation.md) · [Build and run](../extensions/actors/README.md) · [Deployment and rollback](../extensions/actors/deploy/README.md)

**28 December 2026 · Experimental.** A private litek8s installation ran the management and trusted HTTP trials. A reviewed reservation settled three units and one synthetic charge of 42 millionths. The tested site exceeds the proposed memory allowance. Keep protected execution disabled outside the qualified fixture. The tests used disposable identities, stock and repositories. They did not contact a paid model, publish to a public forge or operate a user's cluster.

## Review by milestone

The dedicated branch starts at `dabba892`. The design snapshots are `35ff0dad` and `8c19b911`. Use `git log --reverse --oneline dabba892..HEAD` to inspect the individual changes. The extension has its own workspace and lockfile. It adds no runtime code to litek8s.

| Part | Implemented and exercised | Limits |
| --- | --- | --- |
| 0 · Contract | [Manifest and type checks](../extensions/actors/src/contract.rs) reject missing cases, changed assertions, duplicate IDs and unknown steps. [OpenAPI](../extensions/actors/contract/openapi.json) describes the private surface. | Versioned trial catalog. No compatibility promise across releases. |
| 1 · Authority | [Policy](../extensions/actors/src/policy/tests.rs) and [governance](../extensions/actors/policies/GOVERNANCE.md) cover owners, restrictive parents, delegation, human reviews, sponsorship and changes to rights. [Shadow comparison](../bench/results/2026-12-27-spec17-actors/policy-shadow.json) matched 228 probes across 19 assignments. | Enroll each authority explicitly. The trial maps one application. No general provider certification. |
| 2 · Effects | [Journal](../extensions/actors/src/store/effects.rs) and [crash tests](../extensions/actors/tests/boundaries.rs) cover ten interruption boundaries, final-unit races, lost replies, duplicate receipts, closure and settlement. [Acknowledgment](../extensions/actors/AUDIT.md) uses a separate durable mirror and signing key. | An unknown outcome keeps the hold. An absent lookup cannot prove zero effect. |
| 1–2 · Lifecycle | [Succession](../extensions/actors/src/coordinator/succession.rs), [child accounting](../extensions/actors/src/store/children.rs) and [retirement](../extensions/actors/policies/RETIREMENT.md) cover transfers, directory-confirmed departure, nested limits and concurrent writers. | Handoff covers Support. Reserving capacity does not run a child. Retirement preserves essential evidence and refuses unresolved obligations. |
| 3 · API and MCP | [Transport tests](../extensions/actors/tests/transport.rs) and [process trial](../extensions/actors/tests/site/management.py) exercise mTLS, enrollment, preview, approval, scoped A2A review tasks, withdrawal and restart. A configurable quorum rechecks distinct people at issue. | Human decisions use separate HTTPS requests. Private management supports MCP 2025-06-18, 2025-11-25 and sessionless 2026-07-28. No public OAuth, translation or asynchronous MCP task claim. |
| 4 · Packaging | [CI](../.github/workflows/actors.yml), [management install](../bench/results/2026-12-28-spec17-actors/fedora/live/summary.json), [SaaS comparison](../extensions/actors/tests/site/saas.py) and [rollback](../extensions/actors/tests/site/lifecycle.py) exercise TLS rotation, storage, restart, independent access and removal. | The unchanged application has an alternate path. Only the native inventory checks the object, revision, receipt and charge atomically. |
| 5 · Runner | [Runner](../extensions/actors/src/runner/tests.rs), [Pod grants](../extensions/actors/src/pods/tests.rs) and [site verifier](../extensions/actors/deploy/verifier.md) exercise suspended creation, effective Pod identity, guard expiry, downgrade and cleanup. | Requires administrator handoff, independent admission, a verified kernel policy and fresh signed observations. An unidentified Pod or missing destruction proof can require operator reconciliation. |
| 6 · HTTP | [Real gateway trial](../extensions/actors/tests/common/agentgateway.rs) and [connector tests](../extensions/actors/tests/connector.rs) exercise the shared HTTP and signed downstream MCP path. Both MCP versions, a repeated continuation and HTTP converge on one effect. Withdrawal between rounds prevents issue. | The signer adds a process. Projected worker credentials retain bearer replay risk. No sender-bound or production billing claim. |
| 7 · Recovery | [Restore](../extensions/actors/src/store/recovery.rs), [offline custody and export](../extensions/actors/AUDIT.md) and [PostgreSQL](../extensions/actors/POSTGRES.md) cover missing operations, signed evidence, reconciliation, a stale writer and cold cutover. | One active coordinator. The optional PostgreSQL journal uses a bounded per-tenant projection. No automatic failover, active-active or mixed-version guarantee. |

## Independent integrations

- The [identity trial](../extensions/actors/trials/identity/README.md) exercised Rauthy 0.38.5 with embedded Hiqlite and then PostgreSQL. It covered password and passkey sign-in, distinct audiences, service tokens, group removal and issuer restore. The passkey token lacked the required assurance claim. Sensitive reviews stayed blocked. See the [TLS profile](../extensions/actors/policies/TLS.md) for tested links. Unsupported signatures stay disabled.
- The [Helm trial](../bench/results/2026-12-28-spec17-actors/fedora/97cf0c6f/live/helm-exercise.txt) used Helm 4.0.0, isolated releases and a separate operator. Upgrade and rollback reached revisions 2 and 3. All 96 access checks passed, the sibling stayed unchanged, admission denied an administrator's conflicting dry run and a queued uninstall failed after downgrade. The guest used the Kubernetes API directly for admission checks.
- The [development pilot](../extensions/actors/PILOT.md) exercises bounded reads, exact patches, a pinned offline Rust recipe and separate branch and review operations. The local test forge recovers both lost responses. The [native SDK captures](../extensions/actors/tests/evidence/native-harness.json) cover Pi and Rig with a scripted model. Goose 1.64 exposed `load_skill` for an empty catalog and remains disabled. The [resource evidence](../bench/results/2026-12-28-spec17-actors/fedora/73ff7d10/resources.json) covers seven independent x86_64 KVM probes. No general connected worker or external publication is enabled.

## Oversight and notification routes

The [container trial](../extensions/actors/tests/site/oversight_containers.py) runs two isolated workloads and an unprivileged supervisor. The [site trial](../extensions/actors/tests/site/oversight.py) uses ES256-signed fixture observations for the cluster. The service identity sees markers from one run. Human and agent reports remain advisory. Three distinct denials trigger a hold. The supervisor cancels the assigned run and loses its feed on revocation. The other workload continues. The trial also checks source loss and recovery, independent correction of a false alarm and [offline reconstruction](../extensions/actors/policies/OVERSIGHT.md). [Optional machine review](../extensions/actors/policies/STOCK-REVIEW.md) covers one exact West stock read. Human launch approval remains mandatory.

All three detection cases and six [paging schedules](../extensions/actors/NOTIFICATIONS.md) use synthetic identities. The [sender burst trial](../bench/results/2026-12-28-spec17-actors/notifications-linux-arm64.json) used Linux arm64 and 25 notices. With the binding enabled, sender PSS rose from 5,262 to 5,466 KiB with 25 local handoffs and 100 future sends. With it disabled, PSS stayed at 5,266 KiB with no handoffs or pending sends. There was no commercial spend. The scripted acknowledgment does not measure human response time.

## Protected writes

The [local macOS arm64 comparison](../bench/results/2026-12-28-spec17-actors/gateway-darwin-arm64.json) scheduled ten writes per second for five minutes per route. Each sample used a preapproved order, a durable journal and a separate client against inventory. Job observations came from the fixture. Agentgateway 1.8.1 settled 3,000 operations at 20.317 ms p95 and 22.854 ms p99. The test-only Rust listener settled another 3,000 at 26.711 ms p95 and 72.809 ms p99. Two earlier Rust runs failed while retiring pooled connections. The successful run used an explicit close on the preceding response. The [denial trial](../extensions/actors/tests/common/gateway_denials.rs) exercises 21 invalid projections over each of HTTP and MCP per listener, rotation and interruption. The comparison grants no production approval for the alternate listener.

## Linux arm64 management and settlement

The [three native trials](../bench/results/2026-12-28-spec17-actors/linux-arm64/README.md) used six vCPUs and 8 GiB. Each observed the idle coordinator, the drained coordinator and the guest after removal for five minutes each. Median idle PSS was 18,856 KiB. All 78 proposal and read pairs finished. The 20-way waves returned 16 busy responses before admission. With retries their p95 was 128.327 ms. These are coordinator measurements. They exclude Kubernetes, the runner, the connector and the gateway.

In the [local accounting run](../bench/results/2026-12-28-spec17-actors/linux-arm64/accounting.json), all 3,000 claims settled. Commit latency was 9.109 ms p95 and 33.961 ms p99. After restart, revocation blocked all ten attempts. Managed and direct calls missed 26 and 17 deadlines of 100 ms respectively. Sustained throughput masks these delays.

The [integrated run](../bench/results/2026-12-28-spec17-actors/tests.json) on macOS arm64 passed 261 Rust tests, 24 site tests and five process trials. The [PostgreSQL trial](../bench/results/2026-12-28-spec17-actors/postgres-darwin-arm64.json) used 17.11 with mutual TLS. In each race one writer claimed the order. A lost commit response left one claim and a refused resend. A verified physical backup supported cold replacement. This does not qualify concurrent active replicas.

## Fedora installation and resource limits

The [management site](../bench/results/2026-12-28-spec17-actors/fedora/live/summary.json) used one vCPU, 512 MiB and encrypted storage on unmodified litek8s `3ca9ac32`. Replacing a reviewer credential invalidated the old leaf. Restoring the cold copy preserved the decision. After removal the dedicated namespace and retained volume remained. Two unrelated applications and DNS continued working.

The [execution guest](../bench/results/2026-12-28-spec17-actors/fedora/97cf0c6f/live/versions.txt) used four vCPUs and 2 GiB, with no external NIC. The [live log](../bench/results/2026-12-28-spec17-actors/fedora/97cf0c6f/live/post-revoke.txt) records the settled reservation and two authorized reads. A new launch failed after revocation. [Final inspection](../bench/results/2026-12-28-spec17-actors/fedora/97cf0c6f/live/final-guest.txt) found zero Jobs and only the default account. On that build the runner fenced successful exits when the terminal observation arrived late. Commits `7951ad38` and `956f931d` separate immediate fencing from verified outcome correction and require independent cleanup proof.

The [ten-second sample](../bench/results/2026-12-28-spec17-actors/fedora/97cf0c6f/live/idle.txt) measured 151,905 KiB median PSS and 0.80% of one CPU. Agentgateway used 69,816 KiB, bridge 35,840, coordinator 18,991, connector 13,955 and runner 13,303. This already exceeds the 64 MiB site target before inventory and the verifier. The sample is too short for acceptance. The [local Apple arm64 claim run](../bench/results/2026-12-28-spec17-actors/accounting-darwin-arm64.json) sustained ten claims per second for five minutes. All 3,000 settled. Claim p95 was 2.506 ms and p99 was 3.159 ms. This measures local durable decisions only.

## Reproduction and rollback

Start with the [package commands](../extensions/actors/README.md#run-a-disposable-trial), [site checklist](../extensions/actors/deploy/README.md) and [offline recovery procedure](../extensions/actors/AUDIT.md). Before reversal, disable dispatch, revoke credentials, reconcile holds, obtain signed destruction evidence and preserve the independent checkpoint. Keep restrictions while a worker remains unaccounted for. Never restore an uncertain history into service.

The [original rehearsal](../bench/results/2026-12-27-spec17-actors/rehearsal.json) records 52 cases per engine, 22 harness outcomes and the scripted development timeline. The [original tests](../bench/results/2026-12-27-spec17-actors/tests.json) and 32,440,448-byte Fedora musl binary belong to `cebec1cb`. Check a historical manifest against its recorded revision. Run from the repository root.

```sh
root=$PWD
old=$(mktemp -d)
git archive cebec1cb extensions/actors | tar -xf - -C "$old"
(cd bench/results/2026-12-27-spec17-actors && shasum -a 256 -c SHA256SUMS)
(cd "$old/extensions/actors" && shasum -a 256 -c "$root/bench/results/2026-12-27-spec17-actors/sources.sha256")
```
