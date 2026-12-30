# Spec 17 · Running services and agents on litek8s

**Proposed design · 27 December 2026** · [Implementation plan](17a-actor-implementation.md) · [Standards and research](17b-actor-evidence.md) · [Decision cases](17-actor-cases.json) · [Español](../es/specs/17-actor-extensions.md)

Install a separate application on top of litek8s to govern what people, SaaS services and agents can do. A small site should be able to run a private service, delegate one task, review a proposed change and account for its cost without a cloud account. Removing the application must leave a working Kubernetes cluster.

This spec defines the behavior of **enrolled** actors. The [actor access discussion](actor-access.md) gives the use cases, alternatives and standards behind it. Spec 17 governs where the two differ. The [current qualification record](../spec16-qualification.md) describes what has actually run. No new interface or guarantee below ships with this proposal.

## Start from the effect

Ana asks an agent to reserve three units of SKU-42 at West for order R-17. A warehouse manager must approve. A useful system can tell Ana who owns the agent, which data it can send where, how much it may spend and why it stopped. If the inventory service commits and the reply is lost, the next operator must be able to recover without reserving six units.

| Premise | Design consequence | Observable failure |
| --- | --- | --- |
| Software cannot accept ultimate responsibility. | Every service and agent has a verified human owner throughout its active life. | An ownerless worker can still dispatch. |
| Authority comes from a specific relationship. | Separate ownership, delegation, permission to use an actor and permission to perform an operation. | Sharing an agent shares its creator's access. |
| A caller can choose another client. | Check the same business action at every usable path to the effect. | HTTP succeeds after MCP refuses the same action. |
| Individually permitted actions can combine into a forbidden effect. | Check sources and cumulative limits across operations and children. | A helper publishes a summary of private stock. |
| The component controlling a resource can enforce its limits. | The host controls isolation, the application controls its records and the gateway controls outbound calls. | A manifest claims isolation that the node cannot supply. |
| A remote effect and a local database commit can fail independently. | Persist intent, reserve once and reconcile by stable operation ID. | A timeout triggers a second write or releases an uncertain charge. |
| Every resident component costs memory and adds failure modes. | Share processes where trust permits. Make every extension removable. | An unused feature adds a watch or a failed extension blocks unrelated workloads. |

## Deployment and trust boundaries

Ship a versioned bundle of OCI images, ordinary manifests, a site configuration, a compatibility matrix and an on-demand client. Pin images by digest. Keep its dependencies and releases independent of the litek8s binary. The smallest useful installation runs the coordinator with simulated effects. Add the runner for Jobs and the gateway for protected traffic. A site can supply equivalent remote endpoints.

```text
Human, service or agent ── request, review, stop ──► Coordinator ──► Journal
                                                     ▲       ▲
                       assignments and observations  │       │  claim and receipt
                                                     ▼       │
Kubernetes API ◄──── scoped Kubernetes client ───── Runner    │
      │                                                      │
      ▼                                                      ▼
Worker ──► Pod or VM ──► restricted route ───────► Gateway / connector ──► App
```

The diagram shows dependencies. Model payloads, tool results and provider credentials stay on the data path. A decision carries typed facts and protected references. The API server never proxies provider traffic.

| Owner | Sole responsibility and default | Boundary when replaced |
| --- | --- | --- |
| litek8s | Kubernetes authentication, RBAC, admission, scheduling, Pod identity, runtime, host network controls, quotas and cleanup | Kubernetes APIs and advertised worker capabilities. No knowledge of group mandates, model prices or approval queues. |
| Coordinator | One Rust service with management API, static UI, directory mappings, policy, catalog, inbox, operation state, budget ledger and event delivery | Versioned HTTPS API. One writer to a private SQLite database on persistent storage. No cluster administrator credentials or provider keys. |
| Runner | Separate identity and process using the same extension image. Reconcile assignments into approved Jobs or application deployments, report live UIDs and clean up. | Authenticated assignment API. Namespace-scoped Kubernetes permissions. No authority to approve, change policy or spend. |
| Gateway and connectors | Shared [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) for routing, TLS, load balancing and protocol handling. A trusted connector performs the final check and dispatch where the gateway cannot. | Independently deployed and authenticated per trust domain. A connector gets only the upstream secret and actions it needs. |
| Application | Authorize tenant, object, fields, version and business invariant in the same transaction as the effect. Record the operation ID and receipt. | A typed API or a reviewed adapter with equivalent controls. Reject a protected route if a broader path remains available. |
| Operators and integrations | CLI, UI, MCP and automation use the same caller-scoped API. Export evidence, usage and alerts to independent systems. | [Default and replacement options for all 16 responsibilities](actor-access.md#component-map). No extension reads another component's private database. |

Use modules inside the coordinator for logic that needs one transaction. Use separate processes for distinct trust domains, credentials or scaling needs. Third-party plugins run as unprivileged containers or remote services over authenticated interfaces. No dynamically loaded code in the API server or worker. No mandatory mesh, per-Pod proxy, message broker or new Kubernetes resource type. A future GitOps adapter may reconcile declarative configuration through the same API. Keep approvals, live leases and spend in one authoritative journal.

**Operator workflow.** Select a profile and supply one site file containing the cluster identity, namespace bindings, identity sources, endpoint and secret references, trust roots, enabled adapters and local ceilings. Preflight resolves versions, required privileges and unsupported combinations without creating resources. The installer shows the diff and enrolls a verified human for the platform services before enabling requests. Keep recovery usable with the extension offline. The default view shows effective access, the owner, pending reviews, cost and a stop control. Every refusal explains the failed check without exposing another tenant's records.

**Trust assumption.** Treat tenants, prompts, retrieved documents, tool descriptions, model output and caller headers as untrusted. Operators controlling the node, coordinator, runner or gateway can subvert its checks. Separate hosts, credentials, gateways and evidence custody when those parties must be isolated. Protect alternate access through exec, port forwarding, workload creation, logs, volumes, backups and cloud metadata. An unmanaged external endpoint is outside the guarantee. Show this before enrollment.

## The authorization contract

Every record has a tenant, immutable ID and revision. Use verified issuer and subject for people, cluster and namespace UIDs for placement, and live workload identity for execution. A tenant can span namespaces. The site administrator binds them explicitly. Names, model aliases and session IDs never prove identity.

| Record | Required facts and rules |
| --- | --- |
| Actor and ownership | Type, trusted identity, one primary human owner, acceptance, validity and revision. Include platform services, root actors and automatically created children. A human may pre-accept a bounded child template. Validate every instance. |
| Parents and grants | Require at least one parent by default. Register and review tenant roots explicitly. Reject cycles. Each grant names issuer, recipient, source, actions, objects, fields, conditions, audience, limits, expiry and remaining depth. Delegation requires both use and delegation rights. Further delegation is off by default. |
| Usage and mandate | Independent rights to discover, invoke, inspect, edit, share, delegate and administer. A group mandate names a group, authorized triggers, actions, data, destinations, budget and expiry. Require a named human manager or human delegate at each directing group level. |
| Action and review | Versioned input and output schemas, effects, target revision, data policy, provider bounds, approver eligibility, quorum and expiry. A question supplies information. Access creates a grant. Approval satisfies one review requirement. |
| Run and attempt | Run, initiator, represented person or group, usage grant or mandate, actor version, deadline and shared budget. Each attempt has a new identity, workspace, monotonically increasing generation and expiring lease. |
| Operation and evidence | Stable operation ID, intent digest, dependency revisions, decisions, approval records, dispatch claim, reservations, receipts, outcome, settlement and cleanup. Keep an append-only history alongside current state. |

### Evaluate in this order

1. Verify the caller, workload where applicable, tenant and active human owner. A trusted directory or locally enrolled human identity must establish that the owner is a person. Require their authenticated acceptance. A Kubernetes username alone is insufficient. Protect the first installation with an operator-controlled enrollment step and an independent recovery credential.
2. Select one purpose. Personal use requires current usage rights and the represented person's delegation. Group work requires an explicit mandate and authorized trigger. Never pool members' permissions or turn a refused personal request into a group operation. Promotion and demotion change who may use the actor. Private history, credentials, ownership and execution rights stay separate.
3. Resolve a catalog action and compare the whole request against a complete grant chain. Ordinary delegation is bounded by the **intersection** of all required parents' current rights, the issuer's delegable scope, each grant and the child's duties. Preserve inherited conditions, approvals, deadlines and aggregate budgets. Refuse cycles, missing dependencies and scope comparisons the adapter cannot prove.
4. Enforce platform, tenant, data destination, workload and application restrictions. An explicit denial is final. If ordinary authority is missing, prefer having an authorized person act under their own identity. The child may act only when policy explicitly permits an exception and an independent sponsor who can perform and delegate that exact operation issues a separate grant. Recheck the sponsor at dispatch. Approval alone cannot supply missing rights. Flag **Exceeds parent access**, notify parents and security, restrict it to one use and forbid onward delegation. No exception waives ownership or mandatory controls.
5. Return a reason and one of `deny`, `pending` or `allow`. Pending grants no authority. An external [AuthZEN decision](https://openid.net/specs/authorization-api-1_0-final.html) contributes a boolean check. Workflow state belongs to the coordinator. Timeouts never become permission. Recheck dependencies at the final dispatch decision.

**Change and revocation.** Version membership, ownership, grants and policy. A restrictive parent disappearing must suspend dependent access. Extra rights acquired later never widen an existing grant. Invalidate affected descendants, cached decisions, streams and queued work. Check overlapping group paths before reporting a demotion complete. [OAuth token exchange](https://www.rfc-editor.org/rfc/rfc8693.html#section-2.1) does not supply this propagation.

A human delegate can cover named oversight duties until expiry. An ownership transfer requires authorized handoff and acceptance by the successor in one committed change. Preserve previous attribution. On loss of a valid owner, stop new work, revoke leases, drain or halt affected execution and notify operators. Keep independently authorized containment, reconciliation and reassignment available. Reauthorize before resuming. Signing out does not end ownership.

### Authority across a task

**Identity and freshness.** Link verified aliases to one person for ownership, quorum and separation of duties. If independence cannot be established, do not count a second vote. Use prior actors in an exchanged token for audit only. Consult the current grant graph. For each required external fact record its source, revision if available, observation time and maximum age. Invalidate on verified revocation. A detected update gap or expired evidence requires resynchronization before dependent operations can proceed. An older event cannot restore access. No local lease may outlive the earliest expiry of its required evidence.

Bind each protected object version to the minimum policy revision it requires. If a replica is behind, consult the authority or refuse. If revisions are incomparable, require a resource-side check with equivalent ordering guarantees. Local revocation is ordered against the claim. Display upstream delay separately from any remaining local lease time.

**Data and intent.** Record a structured, versioned purpose with permitted actions, destinations and aggregate limits. Only authorized control inputs may change them. A tool result may supply a validated data field. It cannot select policy, credentials or an approver. Trusted connectors record origin, version, reader restrictions and allowed destinations. Summaries, caches, artifacts and delegated work inherit all applicable restrictions. Recheck on read and send. If the contributing inputs are uncertain, apply the restrictions of all accessible inputs. If that set cannot be bounded, block protected export. Relaxing a restriction requires a separately authorized and audited transformation.

**Cumulative consequence.** For R-17, allow at most three units across operations, including children and uncertain outcomes. Use the same limit key per tenant, order and item across sessions and protocols. The application also checks the limit on every write path. Show the reviewer the original goal, cumulative effect, sources, actual recipient, maximum charge, reversibility and changes since last review. Require fresh phishing-resistant authentication for sensitive approvals. Allow correction without approval. A changed purpose invalidates the old proposal. Reconciliation stays available.

### Oversight and alerts

Assign [oversight](17f-actor-oversight.md) to a person, a rules service in an ordinary container or an AI agent. Scope observation, reporting, intervention, recovery and request review independently. Start with detection and alerting. A verified response rule may pause one attempt. A quiet history never grants permission.

Reuse [notification routes](17g-notification-routes.md) across cluster monitoring, actor health and oversight. Each component selects its own channels, email addresses, phone numbers, Slack destinations and backups. Sharing a schedule grants no access to the underlying events.

## Interfaces and consistency

The following names define the proposed `v1alpha1` contract. Authenticate every request. Derive tenant and identity from verified context. Use a client idempotency key scoped to tenant, actor and method for creates, and an expected revision for changes. Identical retries return the existing result after access checks. Reusing a key with different content or writing a stale revision returns a conflict.

| Caller and interface | Contract |
| --- | --- |
| Administrators and owners · `POST /actors`, `POST /ownership/{id}/accept` | Stage a proposal with a verified owner candidate and allowed template. Only acceptance by that human or a matching prior acceptance can activate it. Record the exact accepted scope and revision. |
| Clients · `POST /operations`, `GET /operations/{id}` | Submit action version, target, expected version, arguments and purpose reference. The coordinator supplies identity, operation ID, digest and dependencies. Return the effective constraints, next eligible role and safe explanation. A preview has no side effects or reusable permission. |
| Clients · `POST /runs`, `GET /runs/{id}` | Select an approved actor version, profile, inputs, purpose, limits and deadline. Return the run ID, current attempt, effective runtime, request references and cleanup status. Never accept a raw Pod spec. |
| Reviewers · `POST /requests/{id}/decisions` | Authenticated answer, approval, refusal or grant decision with request revision and reviewed digest. Enforce separation of duties, unique reviewers, expiry and any human-only rule. A callback or MCP confirmation alone cannot approve. |
| Operators · `POST /actors/{id}/changes`, `POST /runs/{id}/cancel` | Preview and apply owner, parent, sharing, suspension and grant changes through policy. Cancellation fences the attempt before cleanup. Return blocked, in-flight and confirmed results separately. |
| Runner · `GET /assignments`, `POST /attempts/{id}/observations` | Scoped cursor, assignment revision, template digest, deadline and generation. Report observed identities, runtime, conditions and cleanup. Reject stale generations. Re-list on cursor loss. |
| Enforcement point · `POST /operations/{id}/claim` | Authenticate the connector, bind the normalized request, workload and attempt, recheck authority and atomically claim dispatch. Only the winning call may send. A duplicate can inspect status but never acquires another send right. |
| Connector · `POST /operations/{id}/receipts` | Record provider reference, outcome and native usage. Deduplicate by provider and receipt ID. Conflicts or incomplete evidence enter review. |
| Observers · `GET /events` | Scoped, ordered cursor with replay and gap detection. Redact before export. Deduplicate by tenant and event ID. Analytics cannot authorize or settle spend. |

Use `202` with a status reference for pending work, `403` for a refusal, `409` for changed intent or revision, `429` for exhausted limits and `503` for unavailable required checks. Include a stable reason code and correlation ID. A retry may read existing state but cannot replay a claim credential. Never treat a transport timeout as evidence that nothing happened.

Define canonical input after validation and defaulting using [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785.html). Reject ambiguous fields. Bind the digest to tenant, operation, purpose and revision, source IDs, versions and restrictions, actor version, actual and represented identities, owner and parent revisions, grants, mandate, action and schema version, normalized arguments, target version, data destination, ceilings, policy and expiry. Display those same facts for review. A material change requires a new review. Keep the stable intent separate from the attempt generation checked at dispatch.

### The commit boundary

1. Persist the proposed operation. A routine permitted read may use a bounded local grant if policy accepts the revocation delay. Sensitive reads, paid requests and mutations require a fresh claim.
2. In one local transaction compare current revisions and lease, enforce unique operation and approval consumption, check prior and outstanding effects and reserve every applicable quantity and spending limit, mark dispatch claimed and append the audit event and pending export. Never hold the transaction open for a network call. A failed transaction permits no send.
3. If policy requires independent evidence, obtain a verified acknowledgment for this committed claim and intent digest before sending. Missing acknowledgment blocks the send. Count the wait against the claim lifetime. The winning connector checks the committed claim against the actual outbound request and sends once within its validity. Disable transparent retries of effects. Use the stable operation ID at the provider. A revocation committed first prevents a claim. A winning claim may already be in flight when cancellation arrives. Stop what is still controllable and report uncertainty honestly.
4. A verified receipt determines the effect. Settle actual usage once and release only verified surplus. A crash anywhere after claim, including before a known send, requires lookup. Without proof, show `unknown`, hold funds and prohibit replay. Only a qualified provider with durable idempotency may support a separately authorized retry using the same ID. Reversal is a new operation.

Track decision, dispatch, outcome, billing and cleanup independently. For example, cancellation can coexist with a completed write, pending invoice and deleted Pod. Returning success from Kubernetes cannot establish a business effect. The [decision cases](17-actor-cases.json) pin the expected externally visible behavior.

## What the site can enforce

| Profile | Execution and containment | Release condition |
| --- | --- | --- |
| Rehearsal | Local coordinator, synthetic identities, deterministic clock, simulated providers and disposable state | No cluster mutation, credentials for real providers or external effects |
| Trusted task | One administrator-approved image, one restricted OCI Job, temporary ServiceAccount and workspace, resource limits, deadline and no general API token | First live target. Single Linux server with enforcing RBAC, bundled IPv4 crun and the shared bridge route. Trusted code only. |
| SaaS | Deployment and Service, private by default, authenticated ingress, explicit data and backup policies, separate identity per revision and end-user checks on every request | First qualify the application as an inventory endpoint. Qualify outbound enforcement for long-running Pods separately before claiming protected egress. |
| Untrusted task or plugin | Dedicated microVM per attempt with verified host, boot assets, image, storage, network interface and destruction | Block until [Spec 15](15-bundled-microvm-pods.md) and [16j](16j-agent-runs.md) prove isolation and revocation on that exact runtime. A signed interpreter can still run untrusted input. |

**Trusted Job integration.** The [current route](../../src/kube/egress.rs) is opt-in. A plain [trusted Job](../agents.md) has ordinary networking. Its shared route requires a dedicated administrator-controlled namespace, distinct from the [isolated profile](16c-namespace-isolation.md) that currently blocks gateways. Only the runner may submit the approved template there. Grant it no ability to set namespace policy, change a route or grant itself access. Preflight the actual Job, effective Pod, worker guard and gateway listener before enabling an upstream.

Keep the TLS endpoint on the server's configured bridge for this profile. Deploy the gateway independently on the host with that binding. A remote upstream can sit behind it. A generic Service address is not a substitute for a qualified endpoint. The [host guard](../../src/kube/agent/netpol.rs) must hold before process start and during outages. Cover direct IP, translated Services, DNS, metadata, unsupported network families and existing flows. [NetworkPolicy rules are additive](https://kubernetes.io/docs/concepts/services-networking/network-policies/#the-two-sorts-of-pod-isolation) and cannot alone impose this upper bound.

The runner records the cluster, namespace, Job, account and Pod UIDs and approved image. The gateway verifies issuer, cluster-specific keys, signature, validity and exact audience `litek8s.dev/agentgateway`. Match the [projected claims](../../src/kube/sa_token.rs) and signed route, run, attempt and Job UID to that assignment. Obtain cluster and namespace UIDs from trusted enrollment and live observations. A [TokenReview](https://kubernetes.io/docs/concepts/security/service-accounts/#authenticating-service-account-credentials-in-your-own-code) can check the bound token. It cannot replace the custom claim and current attempt checks. Reject missing or stale evidence. The 600-second projection is a credential lifetime, never permission to continue for 600 seconds after revocation.

**Sender identity.** The projected token remains a bearer credential. A valid copy can be replayed while the Pod is live. Limit this profile to the trusted synthetic trial. Where token copying is in scope, require independent proof of possession of a key bound to the attempt and verify it at the gateway. The Job credential terminates there. For OAuth-protected MCP use the [HTTP authorization profile](17b-actor-evidence.md#protocol-and-accounting-profiles) with separate upstream credentials.

**Containment during failure.** Fence an expired attempt at the gateway, storage and runner before replacement. Stop accepting new protected operations on loss of authority. Require independent expiry at every enforcement point. A disconnected runner may leave a process alive. Mark it unconfirmed until host evidence proves cleanup. Do not promise a maximum stop time for a profile without a local mechanism to enforce it.

## Replacement contracts

Use the [open-source component review](17c-actor-components.md) to select a library, standalone adapter or existing site service. A library ships only in a reviewed extension build. A service has its own identity and human owner. Record which facts it supplies, which decisions it can veto and whether it can cause an external effect. Do not grant a read-only integration the credentials to dispatch.

Keep `allow`, `deny` and `unavailable` distinct at an adapter boundary. Only an explicit, well-formed allow from every required check can satisfy the policy portion of a claim. Missing or stale facts, evaluation errors and timeouts block dispatch. Record the adapter revision and reason. The coordinator alone can place an eligible operation in review. An error never becomes a request for an exception.

Each adapter advertises interface version, supported operations and protocol revisions, identity and revocation behavior, eligible destinations, enforced bounds, streaming, cancellation, receipt lookup and idempotency. The operator pins approved versions and verifies claimed capabilities against the same cases. Missing required semantics block that route. Pin alpha versions exactly. After stabilization reject incompatible major versions, ignore only optional additions and never drop a required restriction during translation.

For a native integration use its public discovery mechanism plus a pinned mapping. For a custom adapter expose `GET /capabilities` over mutual TLS. Bind the endpoint identity, allowed tenants, action versions and secret references in operator configuration. Adapter advertisements can narrow that policy only. Give each call a deadline, bound response sizes and queues, and isolate outages per route. Allow retries of lookups. Never retry a dispatch from a generic transport policy.

| Integration | Required behavior |
| --- | --- |
| Identity and policy | Local verified human enrollment or federated OIDC, bound workload identity and local typed rules. Map a partial external directory to stable IDs. Keep delegation, owner validity and hard limits enforced locally even with a remote policy engine. |
| API, MCP and A2A | Resolve HTTP, gRPC and MCP to the same business operation. Filter discovery and recheck actual arguments, server and schema. Authorize resource reads, elicitation, task updates, callbacks, artifacts and child grants separately. Keep approval outside the conversation. Bound fan-out and depth. |
| Models and usage | Pin alias resolution to an approved model revision, region, features, data policy and price. Partition session and cache state by tenant, subject, rights and model. Switching routes requires revalidation. Never silently transfer history. Tool proposals reenter authorization. |
| Spend and capacity | Reserve integer currency units, requests, tokens and bytes across all ancestor limits, including retries and child agents. Separate rate, concurrency and local CPU, memory, storage and time limits. Keep native usage and normalized input, output, reasoning, cache reads and writes with inclusion rules. Missing values stay unknown. Reject hard limits with no enforceable maximum. |
| Data and secrets | Check origin, reader, destination, purpose and retention on each transfer. Default to ephemeral memory. Use encrypted storage and scoped secret references. Strip caller credentials before injecting upstream credentials. Never give provider keys to a Job. |
| Evidence and operations | Correlate Kubernetes audit, decisions and provider receipts by operation. Export sequenced, signed checkpoints to independent storage. Require independent acknowledgment before sending when local tampering is in scope. Omit bodies, secrets and private reasoning. Alert on gaps, privilege changes, unknown charges, lost containment and resource pressure. |

Track negotiated transport protection for each hop and inventory certificate, token, artifact, audit and backup keys separately. Prefer hybrid TLS 1.3 under [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html). Refuse fallback on required routes. Qualify post-quantum signatures, key rotation and verification of old evidence independently under the [migration policy](actor-access.md#security-and-operations). Report unprotected hops.

## When to change litek8s

Start with the public API, then configuration, then an external adapter. Bring a **general mechanism** into litek8s when only the host or server can enforce it, or a matched trial demonstrates a material improvement in footprint, performance, reliability or operational simplicity. A broadly useful feature can qualify if it removes duplicated privileged work for multiple workloads. Document the rejected alternative, trust boundary, disabled cost, upgrade behavior and rollback. Keep business decisions in the extension.

| Candidate | Evidence that justifies a core change |
| --- | --- |
| Workload binding for Deployments | Ordinary Kubernetes observations cannot safely bind a rolling revision to a restricted route. Extend [16i](16i-egress.md) with verified owner UIDs and lifecycle checks for general workloads. Never disguise a Deployment as a Job. |
| Worker-enforced expiry or VM TAP control | A disconnected node can keep using local resources beyond the promised limit, or traffic can leave outside the protected path. Enforce expiry and interface rules at the worker before enabling the affected profile. |
| Compact assignment observation | Measured repeated reads or watches dominate memory or API load after external batching and caching. Compare a scoped, versioned read-only projection with the external baseline. |

Each addition must remain opt-in, preserve Kubernetes behavior for unrelated workloads, have independent tests and expose support before use. No new resident timers, watchers or processes when disabled. Changes that fail these criteria stay external or the dependent feature remains unavailable.
