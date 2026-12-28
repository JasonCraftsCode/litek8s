# Spec 17a · Implementation plan for actor extensions

**Proposed work · 27 December 2026** · [Design and invariants](17-actor-extensions.md) · [Standards and research](17b-actor-evidence.md) · [Español](../es/specs/17a-actor-implementation.md)

**First release goal.** On a disposable Linux site, install the extension without rebuilding litek8s. Register a human-owned inventory service and a trusted support agent. Let Ana inspect access, run a stock lookup, request a reservation and watch a different person approve it. Lose the reply, restart and recover one receipt and one charge. Revoke the agent and remove the extension. An unrelated application and DNS must keep working.

Use synthetic stock and charges. This release makes no claims about real provider billing, arbitrary code, public ingress, multi-node egress or high availability. A failed qualification blocks the affected profile.

The [development agent](#governed-development-pilot) is the first real application. Use its repository, patch, test and publication requirements when freezing the API. Keep inventory as the deterministic failure and recovery trial. The development pilot has separate release gates.

## Delivery units

Ship [one independent image](17c-actor-components.md#container-layout) for `litek8s-actors`. The coordinator serves its own HTTPS API and MCP from the same container. Embed the CEL and Cedar evaluators, schemas, starter policies in CEL Policy YAML and migrations. Keep the CLI and local stdio adapter optional and the UI in a separate project. The execution profile adds runner and connector Pods from that image and a pinned or existing compatible Agentgateway. Neither profile requires rebuilding litek8s.

Start with an independent Rust 2024 package under proposed `extensions/actors/`. Give it its own lockfile, CI, migrations, image build and release. Build and test it without linking the litek8s crate, importing private modules or launching a litek8s CLI or MCP subprocess. Keep the Kubernetes adapter behind the runner interface. A repository split must require no wire changes.

| Proposed path within the package | Deliverable |
| --- | --- |
| `contract/`, `tests/cases/` | OpenAPI, JSON schemas, compatibility checks, deterministic case runner and adapter conformance suite |
| `src/identity/`, `src/policy/`, `policies/` | Separate identity verification, fact retrieval and permission decisions. Implement [both native languages](17-actor-extensions.md#native-policy-languages) and a complete catalog of named checks with versioned schemas. Test the mapping before activation. |
| `src/domain/`, `src/store/` | Ownership, grants, approvals, ledger and audit outbox in rusqlite. Use one writer, bounded queues, indexed lookups, migrations and tested recovery. |
| `src/api/`, `src/mcp/`, `src/client/` | Serve the HTTPS API and Streamable HTTP MCP using Tokio, Hyper, rustls and rmcp. Share authenticated operation handlers. Keep client tools free of authorization logic. |
| `src/runner/` | Assignment reconciliation, Pod verification, stop and cleanup through a narrow Kubernetes client interface. Trial the client features of kube-rs. |
| `src/connector/`, `adapters/` | Built-in typed HTTP connector, pooled connections with per-identity limits and bounded streaming. Test external adapters in separate processes. |
| `deploy/`, `tests/site/` | Base coordinator Deployment, private Service, trust references and persistent volume claim. Separate execution manifests for the runner, namespace permissions, connector and gateway configuration. Keep synthetic inventory separate. |

### Milestones and merge criteria

Steps 0–3 rehearse the actor API and MCP locally without a cluster or external provider. Step 4 qualifies the standalone management container. Step 5 can proceed independently after step 3. Require step 7 before releasing protected execution. Its first business action is an HTTP write with supporting reads. Qualify downstream MCP tool execution separately from management MCP.

| Step | Depends on | Work and exit test |
| --- | --- | --- |
| 0 · Freeze the contract | — | Define tenant keys, `delegated` and `service` modes, parent roles, governance profiles, reviewed intent, live evidence, client and operation keys, errors, adapter capabilities, atomic closure and recovery listing. Pin a manifest of required [case IDs](17-actor-cases.json) and assertions. Reject missing cases, unknown steps, duplicates and schema drift. |
| 1 · Identity and authority | 0 | Run real CEL Policy YAML and Cedar policies against a simulated clock and directory. Test accepted owners, each parent role, bounded delegation, one-use exceptions, personal confirmation, independent reviews, mandates, conditional succession and revocation. Refuse cycles, self-review where independence is required, stale membership and combining unrelated grants. Repeat names across tenants. |
| 2 · Durable effects | 1 | Build the journal, inbox, ledger, mock inventory and reconciliation. Enforce a unique operation per scoped request key, one issue per operation and single use of approvals, exceptions and receipts. Pass all 52 cases with each [local policy catalog](#native-policy-tests). Kill the process at each commit boundary. Race the final budget unit and race delivery against closure. |
| 3 · Offline rehearsal | 2 | Use the API to preview, request, explain, correct, approve, deny, cancel, revoke and export. Return the actual change, authority, exceptions and payer. Have the MCP client submit and track the proposal. Have Lee review and decide through an independent API session. Run without any UI or CLI feature. |
| 4 · Container and SaaS | 3 | Install management on an unmodified disposable site. Verify mutual TLS with actor-specific trust roots, human enrollment, durable storage, independent credentials, recovery and removal. Pass the first three [access tests](#independent-access-tests) with no runner present. For the execution trial deploy inventory separately under its own identity. Check tenant, authorization, revision and idempotency in the application transaction. |
| 5 · Trusted Job runner | 3 | Create the Job suspended and its owned account. Verify approval, effective template, route and worker guard. Register the attempt before activation. Verify one effective Pod, its UID and automatic management permissions before dispatch. Implement administrator handoff and revocation. Recover interrupted creates by UID. Cancel, save results and confirm cleanup. |
| 6 · Protected HTTP | 4, 5 | Put one private connector behind the shared Agentgateway bridge listener. Verify the request-bound identity at the connector. Drop the first `202`, repeat the proposal, approve, race two submissions and lose the reply. Recover one operation, one effect and one charge. Reject injected identity headers, stale attempts and direct upstream access. |
| 7 · Site qualification | 6 | Run the failure and resource trials. [Replace one source of parent permissions](17c-actor-components.md#first-replacement-test) with an isolated HTTP test double. Keep both local engines and the connector unchanged. Rehearse upgrade, failed startup, restore and removal. Publish versions, evidence, costs, limits and rollback steps. |

### Evidence required at each milestone

Use the [research review](17b-actor-evidence.md) to select the applicable tests. Record each combination as passed, failed or unsupported with evidence. A missing required control blocks release of that profile.

| Step | Additional exit conditions |
| --- | --- |
| 0 | Map each guarantee to the component enforcing it and a failure test. Deliberately remove a case, change an assertion and inject an unknown step. Require the contract check to fail each time. |
| 1–2 | Generate small parent graphs. Removing a right must never expand ordinary authority. Compare races with serialized results. Test proposals that bypass the model. Demonstrate that the tests catch omitted owner checks, pooled grants, a dropped source restriction, premature issue and release on an empty lookup. |
| 3 | Exercise both endpoints on one coordinator using separate test identities. Verify equivalent access for equivalent grants, valid MCP origins and refusal of invalid origins. Reject forged reviewers and stale digests. Change the recipient and require new review. Keep unrelated policy evidence private and treat notifications only as hints. No credential leaks or duplicate votes. Disable local CLI and stdio support. API and remote MCP must still work. |
| 4–5 | Pin host, litek8s and gateway builds, protocols, trust roots and data paths. Verify TLS, key rotation and artifact provenance for every enabled profile. Withdraw trust in a cached image. Delay Pod observation, race duplicate Pods and mutate the effective spec. Allow only authenticated readiness polling before verification. Record bearer replay exposure and require rejection without the bound key in any sender-bound profile. |
| 6 | Rotate keys and stop the gateway mid-request. Confirm no fallback. Submit final usage twice after a quantity-only receipt. Require one charge. Reorder duplicate receipts and attempt closure with a different account or digest. Delay or drop a required audit acknowledgment, race cancellation with issuance and crash after commit before returning permission. Prove each outcome from the journal and independent provider state. |
| 7 | Verify the two-Pod profile and that unused integrations create no tasks, watches, listeners or connections. Match preflight to `GET /integrations`. Deny unqualified settings. Compare provider change, local invalidation, last issue and stream closure times. Dropped diagnostics must leave audit and holds intact. Restore with an operation missing from the backup. Repeat after upgrades and advisories. |

### Additional implementation checks

| Step | Deliverable and failure test |
| --- | --- |
| 0 | Define one versioned schema for each action, workflow and template. Include ownership revision, execution mode, restrictive parents, grantor, supervisor duties, data transfers, limits, actual placement and audit level in the reviewed plan. Fail on unknown roles, ambiguous authority or an unverified tenant. |
| 1 | Check [invocation and execution](17-actor-extensions.md#invocation-and-execution-rights) independently. Substitute another user's object, replace a grantor, remove a restrictive parent and present a supervisor as approver. Block each unauthorized path. Reject any attempt to count owner confirmation as an independent vote or to relax its own review policy. |
| 2 | Store conditional handoffs, child reservations and actor revisions transactionally. Race departure against succession, expiry and a competing transfer. After restart require one accepted owner or suspension. Ensure simultaneous child creation, nesting, retirement and replacement cannot reset aggregate limits or grant new authority. |
| 3 | Expose the actual source of every permission, omitted controls and required reviewer in API and MCP previews. Show personal confirmation distinctly. Check that a reviewer enrolled for the transition to organizational governance cannot read pending requests or approve unrelated changes. Start with essential evidence and test redaction and retention under identical IDs in two synthetic tenants. |
| 4–7 | Deploy one organization under standard trust. Exercise an unchanged app behind private ingress and compare with the native inventory transaction. Require accurate [integration levels](17c-actor-components.md#saas-integration-levels). A direct alternate path must prevent a protected route from being enabled. |

## Contract fixture

The [machine-readable cases](17-actor-cases.json) are test inputs and expected results. Implement the runner in steps 0–2. Reset each case to the same pending request with both parents active, all owners verified, Ana allowed to delegate and Lee eligible to approve. Pat can perform and delegate the East reservation but has issued no exception yet. By default the site uses organizational governance, both parents are restrictive and the request uses personal delegation. Setup steps below can select a different fixture before proposal. The provider account identifies the inventory integration separately from the payer. Use integer millionths of one test currency. The provider and coordinator keep independent state.

| Step names | Meaning |
| --- | --- |
| `answer-west`, `approve` | Supply the warehouse answer or have Lee approve the exact pending intent. |
| `request-east`, `cap-at-99` | Start instead with East as the requested warehouse or 99 units of budget. |
| `disable-owner`, `revoke-west` | Disable Mira or remove West from the service parent's current rights. Commit before the next step. |
| `claim`, `claim-four`, `claim-attempt-one`, `race-claims` | Attempt dispatch as recorded, substitute quantity four, present old attempt one, or race two independent claimers for one operation. |
| `deliver`, `receipt` | Apply the winning request at the mock provider without informing the coordinator, then submit the receipt only when instructed. Repeated receipts are identical. |
| `review-as-alias`, `claim-new-purpose` | Reject Ana's second login as a reviewer, leaving the request pending. In the other case present the old approval with purpose revision 2 in the same session. |
| `use-stale-replica`, `old-west-event` | Only revision 26 is readable when 27 is required and the authority is unreachable. In the other case deliver the earlier West permission after its revocation. |
| `read-forecast`, `read-catalog`, `summarize`, `pass-to-child`, `omit-sources` | The stock parent reads each named source, summarizes the SKU and sends it to the support agent. Persist the intersection of allowed destinations before releasing each read. Apply it to the child even if the client omits all sources after restart. Check before review. |
| `hold-same-order`, `hold-other-order` | Seed a sibling's uncertain one-unit reservation for the same SKU on R-17 or R-18 with a separate monetary budget. Keep that hold intact. |
| `restart`, `lookup` | Reopen the coordinator and connector without retrying an effect. Read the receipt by operation ID. Absence leaves both holds intact. |
| `remove-stock-parent`, `disable-sam`, `disable-jo`, `register-with-group-owner` | Remove a required parent, disable the parent's owner, disable the destination's owner or attempt activation with only a group as owner. |
| `transfer-owner`, `remove-reviewer` | Complete Mira's handoff to Ren with verified acceptance or remove Lee's eligibility. The old approval can no longer be used. |
| `sponsor-east`, `review-as-sponsor`, `revoke-sponsor` | Policy allows Pat to grant this one East reservation at the recorded ceiling and payer. Pat normally qualifies as a reviewer. Try counting Pat's own vote or revoke Pat's authority before issue. |
| `delegate-exception`, `reuse-exception` | Try passing Pat's exception to a child or using it for another operation after settlement. Neither attempt changes the original result. |
| `enable-team-mandate`, `revoke-personal` | Make a group mandate available for the same action, then revoke Ana's personal path. Leave the request in personal mode. |
| `share-support`, `share-backup`, `remove-support`, `inspect-as-ben` | Grant invocation to the named group, remove only the support grant or check Ben's effective invocation and history access. Neither group can inspect Ana's prior runs. |
| `change-unrelated`, `deny-west` | Install revision 28 with a change for another action or revision 29 with an explicit West denial. Preserve the reviewed request. |
| `close-if-absent`, `late-delivery` | Request authorized atomic closure and reconcile the returned evidence, or deliver a delayed write with the original key. |
| `effect-only-receipt`, `foreign-receipt` | Submit proof of quantity without final cost or a receipt for a different provider account. |
| `reserve-for-witness`, `cancel`, `acknowledge`, `lose-issue-reply` | Reserve and wait for independent evidence, cancel, present the signed acknowledgment or present it and drop the response after durable issue. |
| `service-order`, `revoke-service-grant` | Start with the catalog function `support.reserveOwnOrder@1` for Ana's R-17. Ana can invoke only that function. The agent has its own West reservation grant limited by its sole restrictive parent, the stock service. Keep Lee's review and the same inventory transaction. When present, `revoke-service-grant` revokes only the agent’s service grant before claim. |
| `supervisor-ben` | Start with Ben as a supervising parent authorized only to pause. Check review eligibility as well as invocation and history during inspection. |
| `authorize-read-and-test`, `preview-read-and-test` | Preview two complete grants from different delegating parents for reading one file and testing that exact snapshot within all restrictions. Only `authorize-read-and-test` approves the workflow and data transfer. Neither creates a merged permission or starts a test. Inventory stays pending. |
| `personal-site`, `require-independent`, `confirm-owner` | Start with Ana as sole human, owner and initiator, with owner confirmation explicitly allowed for the agent proposal. Map all required service owners to Ana. Optionally require an independent reviewer before proposal. Submit fresh, separately authenticated confirmation. No independent human is available. |
| `nominate-ren`, `expire-succession` | Preapprove Ren's verified acceptance for Mira's confirmed departure. Optionally expire only that acceptance. Treat `disable-owner` as confirmed departure. A transfer invalidates the old review. |
| `race-child-creation`, `retry-loser` | Race two distinct requests for the final descendant slot under Mira's accepted template. Retry the losing key after restart. Count live children and durable reservations. Leave inventory pending. |

Where present, `checks.ordinaryDecision` asserts the [decision and reason](17-policy-result.schema.json) for the ordinary permission checks at `claim`, or at `request-east` before any sponsorship. `checks.mayRequestException` asserts the coordinator’s separate eligibility decision at that point. In this fixture, only the missing East permission of `service/stock` qualifies. Keep the original refusal even when a later sponsored operation succeeds.

Compare the operation under test with `expect`. Count `claims` at durable issuance, even if the reply is lost. Count provider effects independently. Check held and settled units, held and spent money, and all additional assertions in `checks` when present. Count sibling holds toward the same tenant, order and SKU limit. Settle each dimension once. Both `crash-before-send` and `lost-reply` must return `unknown` and keep both holds despite different effect counts. In `billing_pending` only the monetary hold remains. Replay against mock providers only.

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
- **Runner client.** Compare a client-only kube-rs build with the [current Hyper transport](../../src/ui/client.rs) and [Job behavior](../../src/agent_runs/live.rs). Keep the existing [MCP and CLI tests](../../tests/mcp.rs). Test lost create replies, resource version expiry and relisting, UID changes, delayed observations, cancellation and restart without an MCP session. No activation before registration or dispatch before verification. Measure release size, idle PSS, CPU, requests per Job and time to readiness. Prefer a shared minimal transport only if it passes the same tests and saves resources without importing private UI or server code.
- **Security integrations.** Validate policy and schema together. Reject incomplete entity data, cross-tenant references and an allow accompanied by evaluation errors. Test a right held by just one required parent. Revoke reviewer eligibility after approval. Fail the sensitive approval path when fresh authentication is unavailable. Measure evaluation latency and loading time for each catalog and idle PSS with both engines in the release binary.
- **[Governance](17-actor-extensions.md#govern-changes-to-authority).** At steps 1–3, propose a policy that lets its author approve it. Require refusal under the active version. Reject a substituted bundle, a stale review and a rollback that restores revoked access. Preview a group promotion, then race a demotion and a review deadline against issue. Record the affected descendants and prove no new claim succeeds after loss of authority. Repeat after restart.
- **Protected execution only.** Check [egress initialization](../../src/kube/egress.rs) and the [bridge configuration](../../src/kube/egress/gateway.rs). The current profile needs one server, RBAC, bundled IPv4 networking, one shared agent route on that server and one approved image digest per dedicated namespace. Check for an existing compatible route before planning a change. Refuse a conflicting route. The operator must schedule a server restart to add, change or remove the startup configuration selected by `LITEK8S_EGRESS_CONFIG`. Reusing it unchanged requires no restart. The installer cannot change it.
- **Restart test.** Measure API interruption and probe DNS and an unrelated application before, during and after restart. Try a bad configuration and a missing guard. A healthy API alone cannot enable protected Jobs. Keep them suspended until the live listener, projected identity, DNS restrictions and denial of alternate routes pass on a disposable probe. Recheck after rollback.
- **Least privilege.** A cluster operator installs the workloads, namespace policy, trust roots and role bindings. Never copy installation credentials into the deployment. In the base execution profile only the runner uses a Kubernetes API token. Scope it to the approved Job and ServiceAccount lifecycle and [assigned Pod operations](17c-actor-components.md#kubernetes-permissions). Test optional installers and cluster-side adapters with separate identities. Scope any necessary cluster and namespace UID reads to named objects. Deny Secret reads, exec, token creation, impersonation, role changes and arbitrary resource proxying. Test each credential separately.
- **Template enforcement.** [Permission to create a Job](https://kubernetes.io/docs/concepts/security/rbac-good-practices/#workload-creation) can indirectly expose mounted data or another account. Keep the runner trusted and its target namespace free of unrelated secrets and privileged accounts. Build Jobs only from local pinned templates and typed parameters. Test rejected changes to the image, command, volumes and account. Where a site must contain a compromised runner, require independent admission checks on creation and updates before enrollment. RBAC alone cannot check the template.
- **Failure matrix.** Test stale stream, directory loss, parent removal, group demotion, owner departure, policy timeout, journal full, provider timeout, duplicate callback, worker partition, changed namespace UID, deleted Pod, restart during cleanup and gateway removal. Force alternate network paths and a permissive NetworkPolicy. Record the last allowed effect, first refusal, stream closure, cleanup confirmation and fate of every hold. No direct fallback or cross-tenant disclosure is acceptable.
- **Evidence.** Run [repository tests](../../CONTRIBUTING.md#test) for affected code. Start with `dev/cargo test agent_runs` and `dev/cargo test --lib egress` for integration changes and run the default suite for core changes. Run the extension suite separately. Use disposable [small hosts](../../CONTRIBUTING.md#small-host-fixture) for privileged tests. Missing prerequisites or expected tests fail that qualification.

### Independent access tests

Run the first three tests at step 4, the runner test at steps 5–7 and the federation tests before enabling a shared issuer. Check denied paths at the server, including audit events and unchanged state. Use dedicated test identities.

| Test | Required evidence |
| --- | --- |
| Actor access only | With an empty kubeconfig and no Kubernetes permissions, use the private API and MCP to propose and inspect a request. An eligible reviewer approves through the API. No Job or external effect occurs in management mode. Cluster discovery or mutation with the actor credential yields no authenticated cluster identity. |
| Cluster access only | A valid cluster operator credential cannot authenticate to either actor endpoint. A separately authenticated person without an actor grant cannot read an inbox or approve. No cluster-admin mapping, including at bootstrap. |
| Independent lifecycle | Inspect admitted Pods for unintended credentials. Block the coordinator's route to the Kubernetes API and exercise both actor endpoints. Stop the actor Deployment and verify unrelated cluster operations and cluster MCP still work. Restore the same actor journal without a second writer. |
| Runner boundary | Submit altered namespace, image and account values through the assignment interface. The runner must reject them before creating a Job. Deny direct cluster calls outside its Role and deny approvals using the runner identity. Stop the runner and verify execution blocks while management stays available. |
| Same issuer | Use separate client registrations. Swap cluster, actor API and MCP credentials across endpoints. Reject wrong token types, combined audiences and a subject linked by email alone. Check issuer configuration prevents minting cross-system tokens. Test the actual cluster authentication chain, including any fallback webhook. |
| Dual access | Give one person explicit access to both. Revoke each local grant separately and verify the other survives. Then suspend the identity at the issuer and measure the last accepted call in each system against its documented freshness limit. |

### Pod handoff tests

At step 5 test [Pod management](17-actor-extensions.md#pod-management) against an isolated litek8s API. Start with the [example RBAC](17-runner-rbac.yaml). Exercise direct API calls under each service identity as well as the actor API and MCP. At every stage verify that the cluster administrator can list, inspect and change all Pods, including hidden ones, even when the actor service is stopped.

| Trial | Required result |
| --- | --- |
| Automatic control | Launch an approved Job. Verify that its Pod automatically permits get, scoped list, watch, patch, update and delete. Deny access to a same-label neighbor and unrestricted lists. Reject missing rights before dispatch. |
| Administrator selection | Add one external Pod as `readOnly`. Verify scoped reads, denied writes and no controller or Helm access. Upgrade to `fullControl`, edit an allowed field and check the audit history. Deny self-enrollment, grant changes and attempts to bypass actor policy. |
| Removal without deletion | Downgrade during a queued delete, then remove an imported Pod and a service-created Pod. Confirm the same UIDs remain running and the administrator retains control. Verify stream closure, cache eviction, denied direct access and no automatic re-enrollment after restart. Require a fresh grant to restore control. |
| Indirect and stale access | Reuse a name with a different UID. Test an overlapping RoleBinding, a parent deletion, a cleanup retry and a replacement replica. Block stale access and refuse to confirm handoff while an indirect path remains. Check grant revisions and cluster audit records. |

### Helm release isolation tests

At steps 4–7 use a disposable site with enforcing RBAC. Install two releases of the same chart directly with Helm in one application namespace, one before and one after starting the extension. Keep the runner's namespace separate. Repeat with the [release adapter](17c-actor-components.md#helm-release-access) before enabling either sharing mode.

| Trial | Required result |
| --- | --- |
| Deploy without discovery | Have the runner create a suspended Job through litek8s, activate it, verify the running Pod, then cancel and clean up. Check cluster audit records for the runner identity. Withhold its API access and verify that launch fails and actor management remains available. |
| Hidden by default | Neither release reaches the actor service, even with matching labels or a shared administrator login. Check for denied direct reads, lists and watches under actor credentials, no inventory in storage, API, MCP or events, and identical responses for hidden and absent names. |
| Share one release | Grant `readOnly` for one tenant. Only authorized readers see the selected status. Verify that a synthetic secret in Helm values never appears. Reject changes and access to the sibling release. |
| Manage one release | Grant `fullControl` and exercise an approved upgrade and rollback. Refuse an unauthorized caller, changes to the other release and a hook outside scope. Verify that the runner's RBAC is unchanged. |
| Withdraw access | Downgrade during a pending uninstall and reject dispatch. Revoke during a status stream and verify closure, cache invalidation and continued application operation. Reinstall under the same name and recreate the namespace separately. Neither inherits a grant. |

### Native policy tests

Evaluate reuse of the [existing Rust CEL implementation](../../src/kube/cel/mod.rs) through an independent crate. Keep Kubernetes admission bindings and API server access outside the actor environment. Test the YAML parser and rule composition separately from expression evaluation. Use the [upstream CEL Policy cases](https://github.com/cel-expr/cel-policy) for the supported features. Load Cedar text and JSON through the same `cedar-policy` library. Preserve Kubernetes behavior if the two applications share code.

1. **Compile before activation.** Declare `principal`, `action`, `resource` and `context` per check. Pin the CEL function set and static and runtime cost limits. Reject undeclared fields, non-boolean CEL results, over-budget expressions, invalid Cedar policies, format mismatches, duplicate keys and ambiguous or missing assignments. Verify the previous revision still serves requests.
2. **Verify the formats.** Test scoped variables, lazy evaluation, nested rules and overlapping conditions. A matching branch that returns `false` must end the check even if a later rule would allow it. Reject a YAML policy whose result is optional or a list. Test the [warehouse rule](17c-actor-components.md#assigning-policy-checks) in CEL Policy YAML, CEL shorthand, Cedar text and Cedar JSON. Verify that a matching Cedar `forbid` overrides a `permit` in either encoding.
3. **Run both catalogs.** Run all [52 contract cases](17-actor-cases.json) with the starter YAML policies and again with independently authored Cedar policies. Require the expected decisions, effects and accounting on each run. Verify the recorded authority, format and revisions. Fail if either run or any case is missing.
4. **Exercise failures.** In the [warehouse check](17c-actor-components.md#assigning-policy-checks), test an empty list, a missing required list and a revoked warehouse. Expect denial for empty or revoked access and `unavailable` for missing data. Exhaust a CEL runtime budget and inject a Cedar evaluation error alongside a permit. For both, require `unavailable`, zero dispatches and no retry through another engine.
5. **Switch languages.** Compare a proposed Cedar replacement for a CEL check without granting it authority. Activate it through the reviewed change process after an approval. Require fresh checks before issue. Repeat the switch back to CEL.

### Input and decision tests

- Validate the [two parent inputs](17c-actor-components.md#assigning-policy-checks) against the base and action schemas. Replay the same snapshot through each engine separately. Require identical [decision and reason](17-actor-extensions.md#decision-and-reason) pairs, including when parent order changes. Reject a string quantity, missing list, duplicate warehouse or extra identity field before evaluation. Reject a validly shaped cross-tenant ID or stale revision even when a branch ignores it.
- Compare an empty verified list (`missing_grant`) with a failed lookup (`unavailable`). Combine the missing grant with a prohibition, then with a timeout. Neither permits sponsorship, in either order. Check a bare external denial (`unclassified_denial`) and an error alongside a Cedar permit (`evaluation_error`). No denied or unavailable path issues a claim.

### Authorization provider tests

Use the same action and actors for each [provider combination](actor-access.md#make-authority-explicit). Test the mapping with local doubles in steps 1–3. Repeat against the exact provider version before enabling an integration.

1. **Sign-in only.** Authenticate a person with no group or machine claims. Grant access explicitly. Use an independently authenticated agent. Reject an ID token as an API credential and a service claiming to be its human owner. Require fresh assurance for sensitive approval.
2. **Facts only.** Map a group to a CEL input, then remove membership. Refuse stale evidence. A grant to use an agent grants no right to delegate, review or spend.
3. **Mixed authority.** Exercise the [inventory mapping](17c-actor-components.md#assigning-policy-checks). Count one authority per check. Deny when the remote provider refuses but a shadow CEL rule allows, and when the provider allows but Cedar refuses delegation. Inject a timeout, missing result and changed resource. Block each without trying another evaluator.
4. **External decisions.** Route all catalogued checks to a test provider and verify zero local CEL or Cedar evaluations. Return allow for everything. A missing human owner, missing grant, self-review, expired approval or exhausted budget must still stop dispatch. Change the assignment after review and verify a fresh decision and trace before issue.

### Rauthy integration tests

Qualify [Rauthy](17c-actor-components.md#identity-mapping) first for new self-hosted OIDC deployments. Pin the release and image digest. Repeat the [independent access tests](#independent-access-tests) with the following cases.

1. Sign in with a passkey and separately with a password. Block sensitive approvals without fresh proof of the required assurance. Verify that service credentials can never satisfy a human review.
2. Obtain separate API and MCP access tokens and verify each has exactly the intended audience. Reject swaps, combined audiences and requests for cluster access. [Brokered sign-in](https://sebadob.github.io/rauthy/work/resource_indicators.html) currently ignores `resource`. Keep that route disabled unless it independently proves audience isolation.
3. Start with token exchange disabled. To enable delegation, require the expected subject, current actor, audience and an independently verified grant. Reject impersonation without the expected `act` claim. Revoke the grant while the exchanged token is valid and verify that the next claim fails.
4. Test [post-quantum support](17b-actor-evidence.md#rauthy-and-post-quantum-support) on an isolated issuer. Exercise mixed key sets, key rotation, header limits and rejection of unsupported signatures through each client and gateway. Rehearse recovery before enabling key generation on a shared issuer. Turning it off leaves existing keys in place. Block any route that cannot meet its declared requirements.

### Identity storage tests

Before enabling a [self-hosted provider](17c-actor-components.md#identity-provider-storage), record the provider and database versions tested. Start with Rauthy on embedded Hiqlite and repeat on managed PostgreSQL while the actor journal stays on SQLite.

1. Verify human sign-in, service credentials, group removal and audience separation on each backend. With both services on PostgreSQL, test that neither database role can access the other's data.
2. Rehearse migration into an empty target with a protected backup. Clear migration settings and restart twice. Verify issuer, subject, client mappings and human ownership remain stable. Refuse unexpected identity changes.
3. Restore the identity provider alone. Reconcile revocations before reopening dependent access. Check that removed access stays revoked, approvals cannot be reused and the actor journal was never rolled back.

### Proposed engineering targets

These proposed limits still need measurement. Use the [small Linux host](../../CONTRIBUTING.md#small-host-fixture) and record build digests, disk, CPU and enabled controls. The 64 MiB site allowance reserves one eighth of a 512 MiB host for the two extension Pods. Revisit a missed target explicitly before recommending that profile.

| Question | Trial and acceptance |
| --- | --- |
| Does an uninstalled extension cost anything? | Compare matched builds on amd64 and arm64 using [16a](16a-capacity-benchmarks.md). No added resident work or unexplained regression outside repeated baseline variation. Report binary size, core PSS, CPU and API p99. |
| How much stays resident? | Target median idle proportional set size (PSS) of **16 MiB** or less for the rehearsal, **32 MiB** for the combined coordinator and **64 MiB** for the full site including connector and gateway. Target under **1% of one core** combined at idle for the site. Count the entire gateway once. Also compare both layouts with the native server and verifier probes included. |
| What does a protected call cost? | At 10 preapproved writes/s for five minutes, target p95 below **50 ms** from gateway entry to the settled local HTTP response with synthetic inventory. Include identity, journal sync and receipt. Report p99, failures, CPU per success and sustained throughput. Compare with the same local application from a separate test client. |
| Are checks fast and revocable? | On one host at 10 decisions per second for five minutes, target p95 under 25 ms for a local claim including journal commit. Report p99 and failures. No claim may win after committed revocation. Target stream closure within 5 seconds on connected nodes. Stop renewing stale observations and cap offline read leases at 30 seconds. Disclose longer upstream identity propagation separately. |
| Does it recover? | Repeat interruption at every state boundary and restore an older backup. No duplicate writes, charges, revived grants or lost confirmed receipts. Require a reconciled journal or a visible recovery hold. Idle resources must return to documented bounds after removal. |

Run three matched trials per architecture. Measure cold start, five minutes at idle, 1, 5 and 20 concurrent tasks, then five minutes after cleanup. Sample all processes together and take the median of the sums. Publish peak memory, per-role PSS and CPU, binary and image sizes, journal growth and whole-host cost including runtime monitors, applications and Jobs. Separate any pre-existing gateway cost from the incremental install cost. Measure each plugin against the same profile with it disabled.

**Identity provider cost.** Report optional identity services and their database separately from the two-Pod target. For each candidate use the same host, session counts and comparable login methods. Measure cold start, idle and post-load PSS, peak container memory, CPU and p95 latency for human authentication, client credentials, refresh and fine-grained decisions separately. Mark unsupported operations. [Published Keycloak figures](17b-actor-evidence.md#keycloak-sizing) guide capacity planning only.

Saturate queues and stall a consumer. Verify bounded memory, refusal before admission, and continued capacity for cancellation and reconciliation. Never trade away durable commits, isolation or fresh authorization to meet a target. If the gateway dominates, benchmark one direct Rust listener separately with the same route, audience, TLS, signing key rotation, workload validation, rate limits, revocation and bypass tests. Never run both listeners for a protected route.

## Subsequent releases

After step 7, qualify each track independently against the [published interfaces](17b-actor-evidence.md#published-interfaces-and-guidance) and [protocol tests](17b-actor-evidence.md#protocol-and-accounting-profiles). Keep the base release installable without any track.

- **MCP execution.** Keep the existing 2025-06-18 test as a regression check. Test 2026-07-28 separately against the same HTTP connector and intent. Lose membership between rounds, replay a continuation, switch transports and try a downgrade. Require at most one issue, identical receipts and equivalent redacted evidence. Qualify OAuth, translation and tasks separately.
- **Policy.** Run the [authorization provider tests](#authorization-provider-tests) and compare the proposed mapping against the active one in shadow mode. Investigate differences before approving the switch. Preserve all independent restrictions and rehearse rollback. Replace inventory separately.

Qualify the following deployment capabilities independently as sites need them.

1. **Federation and oversight.** Start with the [Rauthy integration tests](#rauthy-integration-tests) and qualify an existing issuer through the same OIDC adapter. Add workload federation, external policy, inbox callbacks, independent audit storage and billing export. Replace each adapter during a shadow run that evaluates decisions without sending effects. Test disaster recovery and tenant deletion across providers.
2. **LLM and A2A.** Simulate token accounting, cache isolation, model changes, streaming and child budgets. Qualify one provider at a time against receipts and invoices. Add scoped task discovery, callbacks, human intervention and bounded delegation. Require a hard limit to survive concurrent replicas and partial streams before advertising it.
3. **SaaS egress and worker isolation.** Compare an existing enforcement provider against opt-in core changes for Deployment identity, offline expiry and VM TAP enforcement. Run [16c](16c-namespace-isolation.md), [16h](16h-artifact-trust.md), [16i](16i-egress.md) and [16j](16j-agent-runs.md) on each supported combination. Validate trusted multi-node placement and untrusted microVMs separately.
4. **Agent environments.** Follow the [qualification order](17d-agent-environments.md#qualification-order). Start with preview and patch-only access. Test the boundary without a harness, then compare the actual model request and MCP discovery with the effective grant before and after revocation. Require the dedicated VM checks in track 3 for offline builds. Add a connected harness only after its model and tool routes pass separately. Run the [shared harness cases](17e-harness-adapters.md#how-an-adapter-earns-support) for each image. Qualify Goose first as the provisional default. Test switching to Rig and Pi on new attempts while published environments stay pinned. Publish the tested image inventory, access matrix and cost per task.
5. **Availability and scale.** Replace the single-writer journal with a transactional backend before enabling multiple active coordinators. Prove unique claims and shared budgets across failover, network partitions, stale writers and mixed versions. Qualify post-quantum transport and signatures per integration throughout all tracks.

## Governed development pilot

Start the workflow with simulated providers at step 3. After step 7, run the following stages in order on an opt-in test repository. Use the [verified environment](17d-agent-environments.md#one-plan-for-isolation-and-discovery) and a qualified harness from track 4. Require the model, tool and runtime checks for each stage before enabling it. A missing capability leaves later stages disabled.

| Stage | Deliverable | Exit test |
| --- | --- | --- |
| D1 · Review | Enroll a human-owned agent. Pin repository, base commit, allowed files, model route, payer and shared cost ceiling. Fetch a read-only snapshot through a connector. Show the approved plan and actual catalog. | Let the agent read two files, consult approved documentation and use one remote MCP tool. Reject extra paths, private data in a public query and unapproved tools. No repository credentials in the worker. |
| D2 · Edit | Accept a bounded patch against the base. Allow requests for missing dependencies, target tools and a test recipe. Require approval for expanded access and start a new attempt with verified inputs. | Inspect the exact diff. Reject edits outside scope, automatic project code execution and a changed base. No direct shell, unrestricted downloads or push. |
| D3 · Build and test | Require track 3 dedicated VM qualification. Stage a pinned dependency bundle separately. Run the approved Rust recipe in a fresh offline microVM with no credentials. Bind results to source, patch, dependencies and toolchain. | Verify host isolation, expiry, cancellation and destruction. Check a failed test, missing package and disconnected host. Block publication on failure, stale evidence or an unverified report. |
| D4 · Publish | Show the final diff, test evidence, target repository and branches, downstream CI effects and projected cost. Require explicit human review. Give the branch update and pull request separate single-use approvals, operation IDs and receipts. The scoped connector verifies the branch receipt and exact head commit before opening the pull request. | Recheck base and patch before sending. Block unapproved CI effects, merges and deployments. Drop each response and reconcile separately. Preserve unknown outcomes without retrying writes. Show one pull request on success. |

Across all stages, present a single timeline linking parent grants, reviewers, attempts, model and tool charges, tokens, CPU time, peak memory, outbound bytes, receipts and cleanup. Revoke a parent while a request waits, change the patch after review and exhaust the shared budget from a child. Require zero new unauthorized effects. Reconcile charges already incurred.

### Additional qualification before enabling optional features

| Feature | Required demonstration |
| --- | --- |
| Lifecycle adapter | Validate the application definition and preview privileges. Rehearse installation, scaling, certificate rotation, failed upgrade, compatible rollback, restore and removal without widening the Job runner's role. Recheck route coverage after a change. |
| Remote agents and portability | Use an externally managed laptop client and an external caller. Expire the verifier's evidence and revoke access. Require route denial and honest reporting of unknown remote state. Replay the same assignments, leases, cancellation and cleanup against a second runtime adapter before claiming support. |
| Persistent state and temporary tools | Test each [state class](17d-agent-environments.md#state-between-attempts) across restart, owner change and group demotion. Reject stale restores and concurrent overwrite. Prove an installed tool disappears with the guest and an unsigned environment revision cannot become permanent. |
| Audit and trust | Exercise all [audit levels](17-actor-extensions.md#audit-levels) with synthetic secrets, restricted readers, retention expiry and a failed redactor. For high assurance, isolate keys and coordinator, withhold acknowledgment and submit untrusted worker evidence. Require refusal wherever that evidence is mandatory. |
| Shared hosting | Repeat identical IDs across two tenants with different issuers, policies, keys and administrators. Race claims, cache lookups and restores. Verify isolation of budgets, artifacts, audit exports, retirement and deletion. |

## Rollout and reversal

1. Preflight read-only. Report the selected profile, trust roots, grants, resource estimates and missing capabilities. Start with management alone. Verify it has no cluster access. Enable execution separately for a dedicated Job namespace, first for a read and then the reviewed synthetic write. Never enroll existing workloads implicitly.
2. Back up the journal, identity references, configuration, evidence checkpoints and encryption keys under separate custody. Use backward-readable schema changes first. Canary a new version without a second active writer. Fence old writers and compare pending operations and balances before cutover.
3. On rollback stop issuance and dispatch, revoke leases, drain protected workloads, reconcile outstanding effects and export evidence. Retain host restrictions until every dependent workload is confirmed stopped. If a worker is unreachable, keep it isolated and the removal incomplete.
4. Restore under the lock described below. For removal, revoke credentials and RBAC, then remove extension resources. Release only dedicated bridge configuration after checking for other users. Leave a pre-existing shared route intact. Apply retention policy to evidence and keys. Verify cluster recovery, DNS and the unrelated service.

### Recover beyond the backup

A journal backup cannot establish which operations or revocations followed it. Keep the following evidence outside its rollback domain.

1. **Fence the old site.** Stop issuance, advance a separately protected generation and reject old writers and credentials at the connector and inventory service. Prove the fence before taking a recovery snapshot. If an inventory restore could erase a receipt or closure marker, keep writes blocked until its history is reconstructed and verified.
2. **Establish completeness.** For each tenant and provider account enumerate all retained receipts and markers through a stable snapshot with a verified final position. Check page continuity and retention coverage. Separately verify a continuous record of claims, holds, settlements, grants, owner changes and revocations through a trusted final sequence and digest. A planned cutover may use a signed export under independent custody after draining writers. A periodic checkpoint alone cannot prove that an unplanned outage lost no later events.
3. **Rebuild and reconcile.** Join both histories, including operations absent from the backup. Restore charges, holds, consumed approvals and revocations. Recheck live authority before reopening. If coverage is incomplete, lock the entire affected scope and shared ancestor budgets, including unknown IDs. Expand the lock to the site if the affected scope cannot be bounded. Keep reconciliation and containment available.
4. **Prove it.** Back up before `op41`, complete it, then revoke the grant. Restore the older backup. Recover one effect, one charge and the revocation without resending. Repeat with a missing inventory page, a missing final authority checkpoint and a stale writer. Require a visible lock on gaps and refusal of the stale writer.
