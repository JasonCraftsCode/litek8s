# Spec 17a · Implementation plan for actor extensions

**Proposed work · 27 December 2026** · [Design and invariants](17-actor-extensions.md) · [Standards and research](17b-actor-evidence.md) · [Español](../es/specs/17a-actor-implementation.md)

**First release goal.** On a disposable Linux site, install the extension without rebuilding litek8s. Register a human-owned inventory service and a trusted support agent. Let Ana inspect access, run a stock lookup, request a reservation and watch a different person approve it. Lose the reply, restart and recover one receipt and one charge. Revoke the agent and remove the extension. An unrelated application and DNS must keep working.

Use synthetic stock and charges. This release makes no claims about real provider billing, arbitrary code, public ingress, multi-node egress or high availability. A failed qualification blocks the affected profile.

## Delivery units

The [open-source shortlist](17c-actor-components.md) identifies candidates for each boundary. Start the offline trial with the built-in evaluator and compare rusqlite for the journal. For site tests, try kube-rs in the runner and rmcp in the protocol fixture. Reuse existing Agentgateway, Distribution and OpenBao fixtures only where required. Keep optional services out of the base install.

Start with an independent Rust 2024 package under proposed `extensions/actors/` so changes can be reviewed beside the existing fixtures. Give it its own lockfile, CI, versioned migrations, image build and release. It must build without importing private litek8s modules. A separate repository remains possible without changing the wire contract.

| Proposed path within the package | Deliverable |
| --- | --- |
| `contract/`, `tests/cases/` | OpenAPI, JSON schemas, compatibility checks, deterministic case runner and adapter conformance suite |
| `src/domain/`, `src/store/` | Typed policy and state transitions, SQL migrations, unique constraints, revision checks and transactional event outbox |
| `src/api/`, `ui/`, `src/client/` | Coordinator, static operator UI and on-demand CLI. All decisions use the same authenticated API. |
| `src/runner/`, `adapters/` | Assignment reconciler, gateway configuration and independently deployable connectors |
| `deploy/`, `tests/site/` | Pinned profile manifests, RBAC, preflight, backup, upgrade, removal and disposable integration fixtures |

### Milestones and merge criteria

Each row is a reviewable change or small stack. Merge only with its evidence. The first four rows deliver an offline demonstration. Rows 4 and 5 can proceed independently after row 3. Rows 0–7 form the first site release.

| Step | Depends on | Work and exit test |
| --- | --- | --- |
| 0 · Freeze the contract | — | Pin the supported litek8s revision, gateway build and host profile. Capture the unmodified baseline. Define IDs, canonical request, decisions, errors, capabilities and [cases](17-actor-cases.json). Reject missing cases, unknown steps, duplicate IDs and schema drift. |
| 1 · Identity and authority | 0 | Build the pure evaluator with a fake clock and directory. Cover human acceptance, bounded child creation, intersecting parents, group mandates, exceptions, transfer and revocation. Run identical names in two tenants. Reject a nonhuman owner, cycles, self-approval, stale membership and a request assembled from unrelated grants. |
| 2 · Durable effects | 1 | Implement the journal, inbox, claim, ledger, receipt lookup and mock inventory. Enforce uniqueness on tenant and operation, approval use and provider receipt. Pass all 20 cases below. Kill the process at each commit boundary. Race separate operations for the final budget unit. |
| 3 · Usable rehearsal | 2 | Expose preview, effective permissions, request, approve, explain, cancel, timeline and export through CLI and UI. Run with networking to providers disabled. Show the exact change and who pays. Answering a question grants nothing. Revocation remains available when notifications fail. |
| 4 · Site installation and SaaS | 3 | Add verified human enrollment, private coordinator Service, persistent storage, site TLS, recovery credentials and separate identity for the inventory Deployment. Install with no cluster-wide extension administrator. The application checks tenant, revision and idempotency in its own transaction. Deny direct writes without the required authorization. Restore into a clean site with dispatch locked. |
| 5 · Trusted Job runner | 3 | Build the Kubernetes client against the documented Job shape. Start suspended, create the owned account, validate approval and effective template, activate, observe the Pod, then enable the binding. Recover interrupted creates by UID. Cancel, save the result and verify cleanup. Missing route or worker guard must prevent activation of protected work. |
| 6 · One protected route | 4, 5 | Configure the shared bridge listener. Start with HTTP and one inventory action. Add MCP with the same schema and checks. Test actor identity, competing dispatchers, rotation and loss of the gateway. Compare decisions, receipts and redacted evidence across both protocols. |
| 7 · Release qualification | 6 | Run the failure matrix and resource trials. Follow the [replacement test](17c-actor-components.md#first-replacement-test) to compare embedded Cedar and remote OPA, then swap one policy adapter and the inventory connector independently. Rehearse upgrade, restore and full removal. Publish supported versions, evidence, resource costs, unresolved limits and rollback instructions. |

### Evidence required at each milestone

Use the [research review](17b-actor-evidence.md) to select the applicable tests. Record each combination as passed, failed or unsupported with evidence. A missing required control blocks release of that profile.

| Step | Additional exit conditions |
| --- | --- |
| 0 | Record the exact gateway build, protocol on each side, identity source, trust roots, revocation delay, data paths and unsupported controls. Name the enforcement point and a failure test for every claimed guarantee. |
| 1–2 | Generate small parent graphs and changes. Removing a right must never increase ordinary authority. Compare concurrent outcomes with a serialized reference, including sibling quantity limits, stale policy reads, missing source labels and reordered events. Inject a hostile proposal directly without relying on model behavior. |
| 3 | Compare a chronological log with a consequence view on matched synthetic tasks. Include a changed recipient and an unchanged control. Report missed changes, false refusals, correction success, time and completion. A correction cannot dispatch. Record uncertainty before claiming a usability gain. |
| 4–5 | Verify artifact provenance, key rotation and the available protection on each hop. Exercise an unapproved signer, a cached image after trust withdrawal, a recreated Pod and credential replay. Document bearer exposure in the synthetic trial. Require refusal of a copied token without its bound key for any sender-bound profile. |
| 6 | Keep the existing MCP 2025-06-18 trial as a regression test. Qualify 2026-07-28 separately against HTTP using the same intent. Test lost membership between rounds, a replayed continuation and attempted fallback. A repeated input exchange can produce at most one claim. Require explicit tests for OAuth, translation and tasks before advertising each. |
| 7 | Publish the evidence and unsupported combinations. Compare provider change, local invalidation, final allowed claim and stream closure timestamps. Verify that lost diagnostics cannot undo an audit record or release a hold. Where external acknowledgment is required, withhold it and require zero sends. Repeat the review for upgrades and security advisories. |

## Contract fixture

The [machine-readable cases](17-actor-cases.json) are test inputs and expected results. Implement the runner in steps 0–2. Reset each case to the same pending request with both parents active, all owners verified, Ana allowed to delegate and Lee eligible to approve. Use integer millionths of one test currency. The provider and coordinator keep independent state.

| Step names | Meaning |
| --- | --- |
| `answer-west`, `approve` | Supply the warehouse answer or have Lee approve the exact pending intent. |
| `request-east`, `cap-at-99` | Start instead with East as the requested warehouse or 99 units of budget. |
| `disable-owner`, `revoke-west` | Disable Mira or remove West from the service parent's current rights. Commit before the next step. |
| `claim`, `claim-four`, `claim-attempt-one`, `race-claims` | Attempt dispatch as recorded, substitute quantity four, present old attempt one, or race two independent claimers for one operation. |
| `deliver`, `receipt` | Apply the winning request at the mock provider without informing the coordinator, then submit the receipt only when instructed. Repeated receipts are identical. |
| `review-as-alias`, `claim-new-purpose` | Reject Ana's second login as a reviewer, leaving the request pending. In the other case present the old approval with purpose revision 2 in the same session. |
| `use-stale-replica`, `old-west-event` | Only revision 26 is readable when 27 is required and the authority is unreachable. In the other case deliver the earlier West permission after its revocation. |
| `read-forecast`, `read-catalog`, `summarize`, `pass-to-child` | The stock parent reads one source, summarizes the SKU and supplies it to the support agent. Carry the original destination restrictions through both steps. The inventory write uses that SKU. Check the destination before asking for approval. |
| `hold-same-order`, `hold-other-order` | Seed a sibling's uncertain one-unit reservation for the same SKU on R-17 or R-18 with a separate monetary budget. Keep that hold intact. |
| `restart`, `lookup` | Kill and reopen the coordinator and connector without retrying the effect. Lookup fetches the provider's receipt by operation ID. |

Compare only the operation under test. Check the final result, successful claims, independently counted provider effects, held and settled units, and held and spent money. Quantity limits include all siblings for the same tenant, order and SKU. Unknown effects retain both holds. Also require a single settlement per completed case and no claim on denial. In the two unknown cases the coordinator must give the same answer even though the provider effect counts differ. Replay the suite against each implementation with a mock upstream. Never replay writes against live data.

## Oversight trials

**First acceptance test.** Run a supervisor in its own container beside two actors. Grant it access to only one. Emit known log markers and monitoring events for both. Require only the selected actor's redacted marker and events to arrive. Trigger a verified violation, deliver one alert to a local receiver and cancel the affected run under a specific grant. Confirm the stop, audit attribution and uninterrupted work by the other actor. Deny attempts to read or cancel the other run. Revoke the assignment mid-stream and reject further reads, queued actions and replays.

**Audit acceptance.** Stop the supervisor and reconstruct [what happened and why](17f-actor-oversight.md#explain-what-happened-and-why) from exported records alone. Include a refused intervention, a skipped notification, a missing receipt and an override. Fail on missing reasons, broken evidence links, undisclosed gaps, exposed secrets or an unconfirmed stop reported as complete.

For the optional profiles, configure a human, service and AI agent through the same controls. Require no new resident process for built-in rules. Verify that switching supervisors or disabling one assignment changes no unrelated permission, route or hold.

Qualify [oversight](17f-actor-oversight.md) and [shared notification routes](17g-notification-routes.md) independently. Use the [offline cases](17-oversight-cases.json) with synthetic identities and a fake clock. Require every case. These additions leave the existing authorization cases unchanged.

1. **Rehearsal, steps 2–3.** Replay each detection case from empty state. Each denial gives elapsed seconds, a verified transfer ID and the attempt generation. Count distinct current transfers in the preceding 60 seconds, excluding the left endpoint. Assert the first hold time and one incident per held attempt. A forged event, an AI suggestion and a resource spike alone cannot trigger a hold. Race the hold against a claim and recover a receipt for an already issued request.
2. **Delivery, steps 3–4.** Replay each paging case through second 900 with the [example route](17-notification-route.yaml). Open the selected component's critical episode at zero. Events give elapsed seconds and a simulated input. Verify exact stage times, destinations and final escalation. Test a duplicate callback, an unreachable primary, a revoked contact, a restart and an exhausted SMS budget. Use local receivers only.
3. **Isolation, steps 4–6.** Trigger the same alert name from all three publishers. Change only the runner's Slack channel. Verify the other destinations, timers, evidence and acknowledgments are unchanged. Stop the actor service and verify cluster delivery. Deny forged component names, cross-tenant contacts, hidden Pod evidence, interventions on read-only Pods and stale actions after handoff.
4. **Qualification, step 7.** Check missed incidents, false alarms, time to detect, time to contain and time to human acknowledgment. Test a human report, a rules container and an advisory AI agent. Simulate source loss, a false positive and independent recovery. Require positive evidence for any optional machine review. Verify no automatic review can replace a required human vote. Measure idle and burst memory, queue growth and sender costs with delivery enabled and disabled.

## Integration checkpoints

- **Baseline.** Start from [the qualification record](../spec16-qualification.md), [mock workflow tests](../../src/agent_runs/tests.rs), [template](../../src/agent_runs/template.rs), [live client](../../src/agent_runs/live.rs) and [shared gateway fixture](../../bench/node/shared-gateway.py). Keep the existing CLI and journal usable. Never run the old client and the new runner as writers for the same Job. Use a distinct namespace for site tests.
- **Least privilege.** The installer owns namespace annotations, route configuration, trust roots and role bindings. Grant the runner only necessary reads and watches, creation, patch and deletion of dedicated Jobs and accounts, and narrowly scoped observation of Pods. Keep namespace and cluster UID discovery separately scoped. Deny direct access to Secrets, exec, token creation and policy edits. Test permitted and denied calls with each real identity.
- **Template enforcement.** [Permission to create a Job](https://kubernetes.io/docs/concepts/security/rbac-good-practices/#workload-creation) can indirectly expose mounted data or another account. Keep the runner trusted and its target namespace free of unrelated secrets and privileged accounts. Build Jobs only from local pinned templates and typed parameters. Test rejected changes to the image, command, volumes and account. Where a site must contain a compromised runner, require independent admission checks on creation and updates before enrollment. RBAC alone cannot check the template.
- **Failure matrix.** Test stale stream, directory loss, parent removal, group demotion, owner departure, policy timeout, journal full, provider timeout, duplicate callback, worker partition, changed namespace UID, deleted Pod, restart during cleanup and gateway removal. Force alternate network paths and a permissive NetworkPolicy. Record the last allowed effect, first refusal, stream closure, cleanup confirmation and fate of every hold. No direct fallback or cross-tenant disclosure is acceptable.
- **Evidence.** Run [repository tests](../../CONTRIBUTING.md#test) for affected code. Start with `dev/cargo test agent_runs` and `dev/cargo test --lib egress` for integration changes and run the default suite for core changes. Run the extension suite separately. Use disposable [small hosts](../../CONTRIBUTING.md#small-host-fixture) for privileged tests. Missing prerequisites or expected tests fail that qualification.

### Proposed engineering targets

These are proposed release criteria. Measure the baseline first. Publish failures and revise a target only through an explicit design decision.

| Question | Trial and acceptance |
| --- | --- |
| Does an uninstalled extension cost anything? | Compare matched builds on amd64 and arm64 using [16a](16a-capacity-benchmarks.md). No added resident work or unexplained regression outside repeated baseline variation. Report binary size, core PSS, CPU and API p99. |
| Can a small site afford it? | Run cold and warm trials at idle and with 1, 5 and 20 tasks. Report gateway, coordinator, runner, Pods and host separately. Initial target for coordinator plus runner is 32 MiB idle PSS and under 1% of one core combined. Include the gateway in whole-host capacity. Publish the largest safe concurrency and reject excess before admission. |
| Are checks fast and revocable? | On one host at 10 decisions per second for five minutes, target p95 under 25 ms for a local claim including journal commit. Report p99 and failures. No claim may win after committed revocation. Target stream closure within 5 seconds on connected nodes. Stop renewing stale observations and cap offline read leases at 30 seconds. Disclose longer upstream identity propagation separately. |
| Does it recover? | Repeat interruption at every state boundary and restore an older backup. No duplicate writes, charges, revived grants or lost confirmed receipts. Require a reconciled journal or a visible recovery hold. Idle resources must return to documented bounds after removal. |

## Subsequent releases

After step 7, qualify each track independently against the [published interfaces](17b-actor-evidence.md#published-interfaces-and-guidance) and [protocol tests](17b-actor-evidence.md#protocol-and-accounting-profiles). Keep the base release installable without any track.

1. **Federation and oversight.** Add OIDC, workload federation, external policy, inbox callbacks, independent audit storage and billing export. Replace each adapter during a shadow run that evaluates decisions without sending effects. Test disaster recovery and tenant deletion across providers.
2. **LLM and A2A.** Simulate token accounting, cache isolation, model changes, streaming and child budgets. Qualify one provider at a time against receipts and invoices. Add scoped task discovery, callbacks, human intervention and bounded delegation. Require a hard limit to survive concurrent replicas and partial streams before advertising it.
3. **SaaS egress and worker isolation.** Compare an existing enforcement provider against opt-in core changes for Deployment identity, offline expiry and VM TAP enforcement. Run [16c](16c-namespace-isolation.md), [16h](16h-artifact-trust.md), [16i](16i-egress.md) and [16j](16j-agent-runs.md) on each supported combination. Validate trusted multi-node placement and untrusted microVMs separately.
4. **Availability and scale.** Replace the single-writer journal with a transactional backend before enabling multiple active coordinators. Prove unique claims and shared budgets across failover, network partitions, stale writers and mixed versions. Qualify post-quantum transport and signatures per integration throughout all tracks.

## Rollout and reversal

1. Preflight in read-only mode. Display versions, supported controls, missing dependencies, ownership, resource estimates and proposed grants. Enroll one private namespace and one read route, then the reviewed synthetic write. No existing workload is enrolled implicitly.
2. Back up the journal, identity references, configuration, evidence checkpoints and encryption keys under separate custody. Use backward-readable schema changes first. Canary a new version without a second active writer. Fence old writers and compare pending operations and balances before cutover.
3. On rollback stop issuance and dispatch, revoke leases, drain protected workloads, reconcile outstanding effects and export evidence. Retain host restrictions until every dependent workload is confirmed stopped. If a worker is unreachable, keep it isolated and the removal incomplete.
4. Restore a compatible version in recovery mode. Advance the generation, reject old credentials and reconcile against independent receipts and checkpoints before reopening. If evidence is incomplete, hold affected operations for review. For removal, revoke credentials and RBAC, remove extension resources and lastly release the bridge configuration. Retain or destroy data according to policy. Prove ordinary cluster recovery, DNS and the unrelated service still work.
