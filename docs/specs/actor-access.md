# Who can act, on whose behalf, and at what cost?

**Discussion draft · 27 December 2026** · [Project boundaries](16-production-and-agents.md) · [Spanish](../es/specs/actor-access.md)

This discussion supplies the use cases and alternatives for [Spec 17](17-actor-extensions.md). See the [implementation plan](17a-actor-implementation.md) for the first release and acceptance tests. The [evidence review](17b-actor-evidence.md) separates published standards from drafts and research findings.

Give a person, a SaaS application and an AI agent the same way to **propose an operation, see its limits, ask for access, and inspect the result**. Keep their identities distinct. An operator should be able to stop one operation, one delegation or a whole tenant, then tell which effects were prevented, completed or remain uncertain.

**Every SaaS service and agent must have a named, verified human who is ultimately accountable for it.** This includes group actors, scheduled services and agents created by other agents. No group, role, shared login, workload or automated approval can satisfy or waive this requirement.

**The default rule is that a parent can give a child only permissions the parent currently holds and is allowed to delegate.** Ownership alone grants no access. A child starts with no permissions. Any access beyond a restrictive parent's authority must be separately authorized and visible.

## Start with one business operation

Ana asks a support agent to reserve three units of SKU-42 for order R-17. Mira, the Support manager, owns the agent. Ana is its parent for this task. She can delegate stock lookup, budgeted model use and the right to reserve stock subject to warehouse manager approval. She grants only what this Job needs. The approval requirement follows the grant.

1. **Inspect.** Before starting, show Ana the effective identity, isolation, allowed data, destinations, model, spend ceiling, expiry and who can intervene. A simulation reports missing controls and makes no external calls.
2. **Ask.** The agent asks which warehouse. Ana answers “West”. That fills a field. The answer grants no permission. The inventory service resolves the order, tenant, item, warehouse and current version.
3. **Review.** The manager sees the actual change, requester, executing agent, affected account, quantity, limits, expiry and reversibility. Changing West to East or three units to four invalidates the review. The model's summary is optional context.
4. **Execute.** The gateway verifies the caller. One trusted connector asks the coordinator to recheck the attempt, reserve capacity and record permission to send. The inventory service checks the order version and stock atomically with the write. The first HTTP action and any later MCP tool must reach that same business check.
5. **Account.** Show the receipt, measured cost and remaining authority. If the reply disappears, look up the original operation. Show “outcome unknown” and hold the reservation until reconciled. A second click must never create a second reservation.

The inventory service has its own human owner. It can take a request directly from Ana or from a scheduled replenishment service. The latter shows its own human owner and mandate. No fictional human session is needed.

## What exists in this checkout

| Starting point | Boundary |
| --- | --- |
| [Authentication and RBAC](../auth.md), [API audit](../audit.md), [metrics, logs and alerts](../observability.md) | Kubernetes can decide who may create a Job. The inventory application still decides who may reserve a particular item. API audit alone cannot show the provider's result. |
| [Agent runs](../agents.md) and [tests](../../src/agent_runs/tests.rs) | The local mock rehearses approval, budgets, retries and lost replies. A real `trusted-oci` Job uses ordinary networking by default and [refuses isolated or untrusted namespaces](../../src/agent_runs/live.rs). A dedicated ServiceAccount alone does not restrict egress. |
| [Run ownership today](../../src/agent_runs/mod.rs) | The local journal records the initiating Kubernetes principal. The mock excludes ServiceAccount usernames from human approval. Neither check establishes a verified human owner for a service or agent. |
| [Restricted egress](../../src/kube/egress.rs) and the [shared gateway trial](../../bench/node/shared-gateway.py) | The opt-in route uses a single server, bundled IPv4 networking and crun. The trusted Job can project a 600-second token for `litek8s.dev/agentgateway`. Synthetic HTTP, MCP and chat traffic exercised this path. Verify a live attempt separately from token validity. |
| [Qualification record](../spec16-qualification.md) and [VM plan](15-bundled-microvm-pods.md) | Durable provider billing, recovery of external effects and enforcement on an untrusted VM's network interface remain open. Reject unsupported isolation. |

Everything below is a proposal. Preserve existing cluster defaults. Offer an opt-in profile with pinned versions, one configuration, a preflight check and a removal procedure. Disabled features should require no extra watches, timers or resident services.

### What an operator would configure

Choose a human owner, workload profile, parents, who may use it, data boundary, allowed actions, budget and approval rule. Generate ordinary Kubernetes resources and a reviewable policy diff. Show which component enforces each limit and block activation if one is missing.

- **SaaS application.** Start private, with a service identity, restricted container, resource quota, health checks, rollback and backup policy. Expose selected routes explicitly with a [verified integration level](17c-actor-components.md#saas-integration-levels). Apply per-tenant data and spending limits even when tenants share a deployment.
- **Agent task.** Default to a simulation. For trusted execution, issue a bounded Job with no general cluster credentials. Treat arbitrary code execution as untrusted even when the runner image is signed. Require a dedicated microVM for that risk, including for SaaS plug-ins.
- **Human access.** Default to a personal view of effective permissions and requests. Offer time-limited access to a specific resource. For example, allow a support engineer to view redacted logs for one deployment without granting shell, Secret or bulk export access. Enforce this at the resource or a mandatory proxy and remove broader parallel access first.

## Component map

See [Spec 17c](17c-actor-components.md) for what ships in the Rust executable, which processes run and when to add a provider.

The 16 responsibilities below are interfaces. Start with one `litek8s-actors` coordinator container serving its own API and MCP with [independent access rules](17-actor-extensions.md#separate-access-even-with-one-sign-in). It requires no Kubernetes API credentials. Protected execution adds separate runner and connector Pods from the same image and a shared gateway. Keep admission, scheduling, Pod identity, host enforcement and cleanup in litek8s. Keep model payloads and provider secrets outside the Kubernetes API server.

| Responsibility | Proposed default | Replacement boundary |
| --- | --- | --- |
| Tenant and actor directory | Map trusted issuer and stable subject to a tenant and actor type. Track human ownership, group mandates and parent relationships separately by stable ID and revision. Bind deployments and runs by UID. | Directory sync, SCIM or an enterprise identity graph |
| Authentication | Local enrollment and client certificates for people, short-lived bound ServiceAccount tokens for workloads | External issuer, authentication webhook or [SPIFFE Workload API](https://spiffe.io/docs/latest/spiffe-specs/spiffe_workload_api/) |
| Delegation and credentials | The coordinator records ownership acceptance, grants, source and remaining limits. The assigned authority checks delegation separately from use. Only the connector receives the upstream credential. | OAuth token exchange, workload federation or a credential broker |
| Authorization | Kubernetes RBAC and admission for the cluster. [CEL Policy YAML by default, Cedar or an external authority per permission](17-actor-extensions.md#assign-each-permission-check-once). Applications enforce object ownership and business invariants. | [AuthZEN Authorization API 1.0](https://openid.net/specs/authorization-api-1_0-final.html) adapter to a policy or relationship engine |
| Catalog and trust | Administrator-approved actions with schemas, side effects, data classes, audiences, prices, owners and versions | OpenAPI, MCP discovery, A2A Agent Cards and model registries feed review |
| Requests and approvals | One durable inbox with role checks, deadlines, reasons, escalation and decision history | Ticketing, chat or workflow integrations with authenticated callbacks |
| Operation journal | One transactional store for grants, attempts, approvals, reservations, receipts and pending events. Start with SQLite on one host. | A transactional database for concurrent replicas, or an external workflow engine with equivalent guarantees |
| Workload lifecycle | Deployments and Services for SaaS, bounded Jobs for trusted tasks, fresh workspace per attempt | CRI and RuntimeClass providers. Require a qualified dedicated microVM for untrusted code. |
| Supply chain, keys and storage | Verify image digest, signer and provenance. Use encrypted Secrets, scoped volumes and versioned artifacts. | [SLSA provenance](https://slsa.dev/spec/v1.2/build-track-basics), [OpenBao or external secrets](16l-secrets-registry.md), KMS, CSI and object stores |
| Network | Private ingress, host-enforced egress to approved gateways and restricted DNS for protected workloads | Ingress, CNI or mesh adapters that pass the same isolation tests |
| API, MCP and model traffic | One shared [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) with a private HTTP connector. Qualify MCP and models separately. | Split by protocol, tenant or trust domain. A wrapper may translate a legacy client. |
| Actor communication | Durable tasks, messages and artifact references with access checks on each operation | [A2A](https://a2a-protocol.org/latest/specification/) for remote agents, authenticated APIs or queues for services, inbox for humans |
| Data and memory | Ephemeral by default. Label origin, permitted readers, allowed destinations and retention. | Tenant-scoped document, vector, session and artifact stores |
| Cost and capacity | Shared reservation ledger for provider spend and usage. Local resource requests, limits, quotas and deadlines. | External quota service and [FOCUS](https://focus.finops.org/what-is-focus/) billing export |
| Audit and operations | Append-only decision records, Kubernetes audit, built-in logs, metrics and alerts | Independent evidence archive, OpenTelemetry collector, SIEM and billing systems |
| Management | Versioned actor API, scoped MCP tools and optional thin CLI. Keep human-only approvals in a separate authenticated session. No cluster administration tools. | Existing developer portals, dashboards and MCP clients using the caller's authority |

### Which calls need a central decision?

- **Ordinary reads.** Let the service enforce a short-lived, scoped grant locally when the policy allows that revocation delay. Do not require a trip through a workflow engine for every page load.
- **Sensitive, paid or state-changing operations.** The connector needs a fresh decision from the coordinator. Only the coordinator can consume approval, reserve budget and issue send permission. A timeout after issuance leaves the outcome unknown until reconciled.
- **Notifications and analytics.** Deliver committed events asynchronously with stable IDs. Subscribers deduplicate and resume from a cursor. A delayed dashboard cannot grant access or manage a hard cap.

Use one shared gateway per trust domain. Split gateways when tenants require independent keys, failure domains or data residency. If an upstream only accepts a broad API key, expose a narrow business action through a trusted connector. Report that enforcement ends at the connector. If callers can bypass it or the connector cannot constrain the effect, decline that protected operation.

## Make authority explicit

Use a stable **actor** for a person, service or agent definition. Track the **initiator**, **represented subject**, **current caller**, **executing workload** and **approver** separately. A model name, session identifier, email address or caller-supplied header proves none of these. A long-running SaaS Pod can serve many tenants. Verify the end user's tenant and object rights on each request, including after a queue or background handoff.

| Existing provider covers | How to fill the gap |
| --- | --- |
| Human sign-in only | Link a verified login to a person. If the issuer cannot mint actor API or MCP access tokens, use separately enrolled actor client certificates with bounded validity. Require fresh proof for sensitive reviews. Register agents and services locally and authenticate workloads separately. The starter catalog uses CEL Policy YAML for all permissions. |
| People plus groups or roles | Map approved claims to tenant facts for CEL or Cedar. Refresh membership within the site's revocation limit. Keep personal credentials out of Jobs. |
| Human and machine identities | Map each service credential to a distinct actor. Verify the active run independently. All checks can still run locally. |
| Fine-grained access for people only | Ask the external provider about the person's exact resource rights. Use local policies for agent permissions and any uncovered delegation or review rules. Never present an agent as its owner. |
| Workloads only | Keep workload authentication. Verify owners and reviewers through a separate human identity source. Block activation until a human accepts ownership. |
| Authorization only | Authenticate locally, map stable IDs and ask the remote engine about subject, action, resource and context. Keep local ceilings and the application's final check. |
| Full identity and authorization | The provider may decide every configurable permission. The coordinator still verifies human ownership, parent limits, actual delegation, approvals, workload binding and budgets and records the evidence. |

Use [OAuth security best practice](https://www.rfc-editor.org/rfc/rfc9700.html), [token exchange](https://www.rfc-editor.org/rfc/rfc8693.html) and [rich authorization requests](https://www.rfc-editor.org/rfc/rfc9396.html) when supported. Restrict audiences and bind tokens to senders where supported. Validate the grant chain at issuance and on use. Historical actor claims help with attribution. They cannot establish current permission. Consume [CAEP revocation events](https://openid.net/specs/openid-caep-1_0-final.html) where available and bound stale access with expiring leases.

### Human ownership and group mandates

Use **one primary human owner** per service or agent so the person responsible for access reviews, incidents and retirement is always clear. Verify the person through a trusted identity source and record their acceptance under their own login. Store a stable identity reference, scope, effective time and ownership revision. Require a current assignment at registration, activation and renewal. The person need not stay signed in.

For a child created automatically, a person may accept responsibility in advance for a bounded class of children. Record that person on each child and reject creation outside the accepted scope. For an external SaaS integration, name the person responsible for its use in this tenant.

Give each group that directs work, from the organization to a team, a named human manager or designated human delegate. For a group actor, propose that group's manager as owner. A delegate can accept ownership through an explicit handoff. Even for nested groups or several parents, resolve the assignment to a specific person. A directory's [SCIM manager field](https://www.rfc-editor.org/rfc/rfc7643.html#section-4.3) can suggest a candidate. A reporting-line change alone cannot transfer ownership.

| Use of the Support agent | Authority for this operation | Human owner |
| --- | --- | --- |
| Ana starts a personal task | Ana's delegation, bounded by the agent's permissions | Mira |
| Ben starts his own task through group access | Ben's delegation, with his own data and limits | Mira |
| The agent prepares Support's weekly inventory report | A separate mandate to read West stock and publish to the Support workspace | Mira |

In the third case the agent **acts for Support**. Require an explicit grant from an authorized parent and record the group, allowed triggers, actions, data, recipients, budget and expiry. Use the agent's own credentials. Never pool members' permissions or borrow Mira's session. A member needs separate permission to trigger a group operation or read its results. A denied personal request cannot switch to group authority. Show the acting group, actual initiator, human owner and approving person separately.

**Absence and succession.** Mira can delegate specific oversight duties to another verified person for a fixed period while remaining accountable. To change the ultimate owner, require an authorized handoff and the successor's acceptance. Switch assignments atomically, retain the previous owner on past events and revalidate affected grants, mandates and approvals. A delegate's term ending cannot silently transfer ownership. A [conditional handoff](17-actor-extensions.md#successors-and-autonomous-children) can be accepted in advance. Check the exact trigger, validity and successor at transfer.

**Loss of ownership.** If the owner leaves, becomes ineligible or can no longer be verified within the permitted freshness window, suspend the affected actors unless an authorized handoff commits atomically. Block new work, grants and dispatch, revoke leases and bring active work to a safe stop. Alert the responsible group and tenant administrators. Preserve independent controls for containment, reconciliation and reassignment. Resume only after verifying an active human owner and reauthorizing the work. Plan handoffs before departure to avoid interrupting a service.

### Parent actors and delegation

Give each managed actor one or more parents that limit its permissions by default. Explicitly register and review the few parentless actors that establish a tenant's initial authority. The human ownership requirement applies even at the root. Reject cycles and self-parenting. Creating a child, managing its lifecycle, using a permission, delegating it and approving a request are separate rights. Neither parenthood nor ownership authorizes impersonation or access to private data.

**Intersect the limits of all restrictive parents.** This is the default [parent role](17-actor-extensions.md#parent-roles). A delegating parent can supply scoped grants. A supervising parent has only explicitly assigned oversight powers. One authorized parent can issue an ordinary grant within that shared limit. Policy can require others to sign off. Further delegation is off by default. For delegated actions check the represented subject's delegable rights, every source grant, the child's permitted duties, tenant and platform limits, workload restrictions and resource policy. Explicit denials win.

| Ana and a support service are both parents of an agent | Decision |
| --- | --- |
| Ana can read West and East. The service can read West. Ana may delegate reads. | Ana can grant a West lookup for SKU-42. East is outside the shared limit. |
| Both can reserve stock. Ana lacks permission to delegate reservations. | Ana cannot grant it. The service may grant it only if it has that delegation right. |
| The agent may read West and asks to pass the grant to a helper. | Refuse unless the grant explicitly allows another step. The helper must satisfy the same checks. |
| The service loses West access. | Block dependent grants, including the helper's. Restoring the service's access does not reactivate revoked grants. |

At issuance, show the parent **what I can use, what I can delegate and what this child will receive**. Require one complete source of authority for the requested operation. Never combine an action from one grant with a target from another. Compare actual objects, fields, conditions, audiences, deadlines and limits using the action's schema, as discussed in [RFC 9396 §6.1](https://www.rfc-editor.org/rfc/rfc9396.html#section-6.1). Refuse an ordinary grant if containment cannot be established. Preserve approval requirements, decrease remaining delegation depth and charge siblings against shared ancestor budgets.

Store each grant's issuer, recipient, source grants, parent set revision, scope, restrictions, expiry and revocation state. Recheck the dependencies on use within the permitted revocation delay. Loss of authority invalidates dependent access down the chain. New parent privileges never expand existing grants. [OAuth token exchange](https://www.rfc-editor.org/rfc/rfc8693.html#section-2.1) alone does not propagate revocation.

Treat a parent change as a privileged operation. Preview affected descendants, suspend grants bound to the old parent set and require fresh authorization. Losing a required parent must never silently remove its limits. A supervisor taking over gets a new identity binding and invalidates the old attempt.

### When a child needs more access

If Ana can only read stock, she can request a reservation where policy permits requests. Prefer having an authorized warehouse manager execute it under their own identity. The agent receives only a permitted receipt. Neither Ana nor the agent acquires the manager's permissions.

If the agent must execute, allow a separate **exception grant** only where tenant policy explicitly permits it. Require an independent sponsor who can perform the operation and delegate it to this child as an exception. Ordinary action approval cannot supply missing rights. Bind the grant to the exact child, operation, destination, reason, cost ceiling and short deadline. Allow one use, forbid onward delegation and recheck the sponsor before dispatch. Explicit denials, tenant boundaries, workload restrictions and resource policy still apply.

Show **Exceeds parent access** before activation and throughout use in API responses and audit history. Name the affected parents, extra rights, sponsor, reviewer, expiry and revocation control. Notify parents and security monitors on issuance and use. Log refusals, expiry and revocation. Check direct roles, groups and external credentials for additional access at enrollment and on change. Flag discrepancies and block protected execution until excess access is removed or covered by an enforceable exception. [Kubernetes RBAC grants are additive](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#role-and-clusterrole), so the [existing escalation checks](../../src/kube/rbac.rs) alone cannot enforce a live parent limit.

### Promotion and demotion between personal and group use

Keep four independent settings for the same actor ID.

| Setting | Question | Example |
| --- | --- | --- |
| Human owner | Which person is ultimately accountable? | Mira |
| Parents | Who limits its authority for this task? | Ana |
| Usage scope | Who can discover it or start a run? | Ana alone, selected users, or the Support group |
| Execution permissions | What can it do for this caller? | Read stock at warehouses both the caller and agent may access |

**Promotion** broadens the usage scope. **Demotion** narrows it. Offer both operations through the API. Authorize discovery, use, viewing other runs, editing, sharing, delegation and administration independently. Group membership alone confers no ownership. For a human actor, allow a group to request their help or approval while preserving individual sign-in.

1. **Preview the change.** Show the effective users and groups gained or lost, other access paths, shared data, active runs, quotas and payer. Require permission to change sharing. Apply the configured review rule to the exact actor version and scope change. Record the old and new scope, requester, reviewer, reason and effective time.
2. **Share the reviewed version.** For example, allow members of Support to start their own runs for seven days. Bind the grant to the group's stable ID. Show that future members can use it during that window. Keep Ana's credentials, conversations, memory, artifacts and approvals private. Require a separate grant for shared data or a team budget. A change in parents or execution permissions needs its own review.
3. **Check each caller.** Bind each run to one verified caller and a versioned usage grant. For delegated work check current membership and the caller's delegation alongside the actor's limits. If Ben can read only East and the agent only West, Ben can launch it but cannot read either warehouse through it. A scheduled team task needs an explicit mandate. A [service function](17-actor-extensions.md#invocation-and-execution-rights) requires a separate scoped invocation right and the service's own execution grant.
4. **Withdraw access.** On demotion, expiry or membership loss, block new use through the affected path. Invalidate only the approvals, queued actions, child grants and sessions that depended on it. Stop affected streams within the declared revocation bound and reconcile dispatched work. Preserve audit evidence and existing data ownership. For “Ana only”, remove every other usage path or report the change as incomplete. Re-sharing requires fresh grants.

### Separate questions, access and effects

| Request | Successful result | Example |
| --- | --- | --- |
| Question | A typed answer from an eligible respondent | Choose West |
| Access | A revocable grant with scope, expiry and use limits | Read stock at West for ten minutes |
| Action | One approval for an immutable operation | Reserve three units for R-17 |
| Delegation | A narrower child grant with a named recipient | Ask another service to read one SKU |
| Change of usage scope | A new revision of who can use the actor | Share with Support for a week, then return to Ana only |
| Ownership transfer | An accepted, versioned handoff to a verified human | Mira's successor accepts responsibility for the Support agent |
| Emergency intervention | An expiring, separately authorized action with reason, notification and later review | Stop all outbound calls for this tenant |

Allow routine, low-risk actions within explicit limits. Use independent reviewers, quorum or [phishing-resistant step-up](https://pages.nist.gov/800-63-4/sp800-63b/aal/) according to risk. Automated reviewers can check policy or evidence. A human-only requirement must be satisfied by an authenticated human. Separate requester, reviewer and policy administrator for sensitive changes. Deduplicate reviewer identities, forbid self-approval there and expire unanswered requests. A chat reply, tool hint or `confirm: true` is insufficient. In the [personal profile](17-actor-extensions.md#govern-changes-to-authority), explicit owner confirmation can satisfy only checks that permit it. It never satisfies an independent review.

## Contracts between components

Use one versioned operation record across transports. Send references to sensitive data. Derive security fields from verified sources. The following is illustrative, with abbreviated identifiers.

```json
{
  "version": 1,
  "tenant": "shop-8",
  "initiator": "user/ana",
  "caller": "agent/support",
  "ownership": {"humanOwner": "user/mira", "revision": 3},
  "actingFor": {"type": "person", "id": "user/ana"},
  "workload": "pod/p7",
  "usageGrant": {"id": "u8", "revision": 2},
  "grant": "g12",
  "parentSetRevision": 4,
  "run": "r9",
  "attempt": "a2",
  "operation": "op41",
  "action": "inventory.reserve@1",
  "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
  "arguments": {"sku": "SKU-42", "quantity": 3},
  "audience": "inventory",
  "policyRevision": 27,
  "budget": "b9",
  "expiresAt": "2026-12-27T18:10:00Z"
}
```

For the weekly report, `actingFor` identifies the Support group and the record references its mandate and revision. The initiator identifies the scheduler or person that triggered the run. The owner stays Mira. Derive these fields from trusted records.

1. **Resolve and decide.** Map the wire request to the catalog action and validated, canonical arguments including defaults. Verify Mira's ownership, Ana's right to use the agent (`u8`), the agent's authority to reserve (`g12`) and the current parent set. Reject ambiguous inputs and stale revisions. Return allow, deny or pending with a reason, policy revision, expiry and required checks. AuthZEN's decision is boolean. The workflow owns pending requests and must never reinterpret a denial as permission to ask for an override.
2. **Bind and check.** Bind the reviewed intent to the actual owner, parent set, mandate, grants and review rule. Store exact revisions and reviewer evidence separately. Recheck dependencies, current policy, approvals, membership and attempt before dispatch. An unrelated edit can pass. A different authority or effect needs fresh review. A replacement attempt may reconcile an old effect without acquiring permission to repeat it.
3. **Reserve and dispatch.** Follow the [commit rules](17-actor-extensions.md#the-commit-boundary). If an independent acknowledgment is required, reserve first and withhold permission until it arrives and the final checks commit. The connector then checks the lease, sends once and passes the stable operation ID. Never wait on the network inside a database transaction.
4. **Reconcile.** Verify and deduplicate receipts. A missing receipt cannot release a hold. Require final evidence of the effect and charge, settling each separately. A provider can prove absence by atomically closing the operation against late writes. Cancellation blocks future issuance and attempts to stop streams. Reversal is a separately authorized operation.

Adapters declare interface version, supported actions, identity evidence, data locations, revocation latency, streaming, cancellation, usage precision, enforced bounds, idempotency and lookup support. Reject a route missing a required property. Authenticate adapters, isolate their credentials and give them deadlines. Compare a replacement on recorded, redacted decisions without executing twice. Drain old leases, migrate pending records and verify rollback before cutover.

## One gateway, different enforcement points

Share authentication, routing, load balancing, rate and concurrency limits, timeouts and telemetry. Separate inbound client identity from outbound credentials. Build the upstream request from approved fields. Revalidate redirects and destinations. A gateway cannot enforce an operation it cannot inspect. Require an application adapter for opaque, batched or multi-effect calls, or disallow them in a protected profile.

| Path | What the adapter must understand |
| --- | --- |
| HTTP and gRPC | Method, route, object, fields, size, streaming and idempotency. Enforce object ownership in the service. A generic POST permission is too broad. |
| MCP | Filter discovery by permission. Recheck server identity, tool, schema version and arguments at invocation. Control resource reads, prompts, elicitation, extensions and legacy sampling separately. Treat descriptions, annotations and results as untrusted. |
| LLM | Resolve a model alias to an allowed provider, model version, region, data policy, context window, tool support and price. Record the actual choice. Tool proposals go back through authorization. |
| A2A | Verify the peer behind an Agent Card. Scope task creation, subscription, artifact access, callbacks, cancellation and subdelegation independently. Cap fan-out, depth, time and shared spend. |

Pin protocol versions on both sides. [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/changelog) has a stateless core and optional tasks. Partition discovery caches by authorization scope. For MCP over HTTP with OAuth apply [HTTP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) at each boundary and obtain a separate credential for each upstream. The [local stdio server](../../src/mcp/mod.rs) supports earlier revisions. Qualify those separately. Map [A2A](https://a2a-protocol.org/latest/specification/) input and authentication waits to inbox references. Keep the actual decision in the workflow service.

### Model sessions and cost

- Give users a stable alias and show the resolved route before execution. Keep conversation history, provider session, cache key and authorization lease separate. Pin an active session to a compatible route. On model switch, recheck residency, retention, features, pricing and consent to transfer history. Start fresh if state is incompatible. Disable silent fallback across trust boundaries.
- Scope reusable state to tenant, authorized principal, data permissions, provider, model and tool revision. Recheck access on reads and invalidate on revocation. Disable shared response caches by default. Record cache performance without logging prompts or private reasoning.
- Preserve provider usage fields alongside normalized input, output, reasoning, cache reads and writes, modality, tool fees, price version and currency. Mark unavailable counts as unknown. [OpenAI reasoning tokens](https://help.openai.com/en/articles/4936856-understanding-and-counting-tokens) can already be included in output. [Claude input accounting](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) separates cache reads and writes. Adding every reported counter double-counts some calls.
- Reserve a conservative upper bound across tenant, project and run before each call, including retries and child agents. Share the ledger across replicas. Enforce request, token, byte and concurrency limits separately. Settle from final usage and reconcile against invoices. If a stream ends without usage, retain the hold. Offer a hard cap only when the provider and route can enforce the bound. Otherwise show an estimate and reject hard-cap requests.

## Security and operations

**Protect the whole path.** Following [NIST SP 800-207A](https://csrc.nist.gov/pubs/sp/800/207/a/final) and [Kubernetes multi-tenancy guidance](https://kubernetes.io/docs/concepts/security/multi-tenancy/), check each trust boundary. Before startup verify which [isolation](16c-namespace-isolation.md) and [egress](16i-egress.md) controls can coexist. The isolated profile currently blocks the shared gateway. Cover DNS, direct IP, metadata, private Services, host sockets, volume access and administrative paths such as exec and port forwarding. Reject unsupported network families and runtimes. Restrict who can change routes, read secrets or deploy a privileged substitute. A compromised host or gateway can still act within its authority. Use separate nodes, gateways, keys or clusters where that risk is unacceptable.

**Control data leaving the system.** A right to read a customer record does not imply permission to send it to a model or another tenant. Enforce source-to-destination rules on retrieval, model input, tool arguments, logs, browser profiles and artifact export. Separate untrusted content from privileged instructions. For sensitive actions, allow only validated fields from approved sources. Set deletion deadlines for workspaces, caches, backups and retained evidence. Include restore and tenant deletion in tests.

**Migrate cryptography by connection and purpose.** The [TLS code](../../src/kube/tls.rs) already tests hybrid negotiation with compatible clients. Inventory each hop, including external providers, plus certificate, token, artifact and audit signers, key wrapping and backups. Record negotiated protection. Prefer TLS 1.3 hybrid key agreement such as X25519MLKEM768 under [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html). Reject downgrade where required. [NIST FIPS 203, 204 and 205](https://csrc.nist.gov/projects/post-quantum-cryptography) cover ML-KEM for key establishment and ML-DSA and SLH-DSA for signatures. Migrate signatures separately as formats, libraries and verifiers interoperate. Test key rotation, old evidence verification and restore under a [crypto agility plan](https://csrc.nist.gov/pubs/cswp/39/upd1/considerations-for-achieving-crypto-agility/final). Report gaps explicitly. Hybrid transport alone provides no assurance about signatures or permissions.

**Expose management controls through the API.** Return answers to “What can I do?”, “Why was this denied?”, “Who can approve?”, a scoped inbox, a run timeline and spend totals. Authorize view, request, answer, approve, delegate, pause, cancel, revoke, take over and export separately on every client. Allow a security service to suspend a route without permission to read customer data. Show the effective runtime, outstanding leases, active streams and confirmed stop time. An unavailable policy, budget or durable audit store blocks new protected effects. Keep stop and recovery controls independently reachable.

**Keep evidence separate from diagnostics.** Record the actor chain, human owner and ownership revision, represented person or group, mandate, operation and attempt IDs, policy and schema revisions, decision and reason, reviewer, destination, limits, usage, outcome and receipt reference. Audit handoffs, denials, policy changes, emergency use and evidence access too. Exclude credentials and private reasoning always. Apply the [audit level](17-actor-extensions.md#audit-levels) before retaining other content. Export sequenced records with signed checkpoints to independently controlled immutable storage. Alert on gaps and test restoration. A local administrator can alter a local file. Require an independent acknowledgment before dispatch when that threat matters.

Correlate traces and logs by operation ID. Keep high-cardinality IDs out of metric labels. Pin [OpenTelemetry GenAI conventions](https://github.com/open-telemetry/semantic-conventions-genai/blob/main/docs/README.md) for export. Alert on unusual access, stalled approvals, budget burn, unknown charges, lost enforcement, CPU throttling, memory pressure, storage growth and queue delay. Track time to revoke, approval burden and successful task completion together.

## What to prove first

1. **One tenant, one read, one write.** Build on the [inventory fixture](../../bench/node/shared-gateway.py) with a simulated reservation. Exercise a person, service and trusted Job through HTTP. Show one timeline. Test changed arguments, expired approval, competing dispatchers, a lost reply and restart. Require at most one effect and one settlement. Repeat over MCP before offering that protocol.
   - Grant a lookup through two generations. Remove a restrictive parent, revoke an ancestor, introduce a cycle and add a broader external role in separate trials. Verify no silent increase in access. Race siblings against the last budget unit.
   - Compare ordinary approval with a sponsored exception. Verify parent notification, visible scope and a single recorded use. Reject replay and further delegation. Block dispatch if the sponsor loses authority or policy explicitly denies the action.
   - Expand use from Ana alone to Support, remove Ben mid-run and return to personal use while another group still has access. Verify that Mira remains the owner, private history stays private, stale grants fail, overlapping access is reported and a later promotion cannot revive an old approval.
   - Reject a group-only owner, a service posing as a person and a child outside its owner's accepted scope. Exercise a scheduled group task and deny personal access to its results. Expire a delegate, disable the owner mid-run and transfer ownership. Verify suspension, no reuse of stale approvals and correct attribution before and after the handoff.
2. **Two tenants and a provider swap.** Reuse names across tenants, remove a grant mid-stream, recreate a namespace and restore an old backup. Verify no stale access, leaked cache or duplicate effect. Replace the identity or policy adapter and then the gateway. Run the same allow and deny cases. Measure latency, idle memory and revocation delay with each feature enabled and disabled.
3. **Live models and delegated tasks.** Qualify one provider at a time against measured usage, invoice differences, disconnects, simultaneous calls, warm caches, model changes and child tasks. Keep unverified hard limits unavailable.
4. **Untrusted execution.** Follow [the dedicated VM tests](16j-agent-runs.md). Require verified boot artifacts and host policy, enforcement on the VM's TAP interface, partition handling, revocation and verified destruction of temporary state. Refuse a downgrade to a container.

Use [AgentDojo](https://arxiv.org/abs/2406.13352) to shape tests with hostile tool results and [CaMeL](https://arxiv.org/abs/2503.18813) to explore separating instructions from data. Measure whether reviewers catch material changes and how often routine work interrupts them, informed by [research on agent–human interaction](https://arxiv.org/abs/2605.24309). Treat [OWASP's agent risks](https://genai.owasp.org/agentic-applications-2026/asi03-identity-and-privilege-abuse/) as a threat checklist. The [NCCoE project](https://pages.nist.gov/nccoe-ai-identity/index.html) and [OpenID AAuth draft](https://openid.net/specs/aauth-protocol-1_0.html) are evolving work. Keep them replaceable as the evidence develops.
