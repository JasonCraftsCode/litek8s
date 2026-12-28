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
