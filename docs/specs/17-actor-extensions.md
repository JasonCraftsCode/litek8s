# Spec 17 · Running services and agents on litek8s

**Proposed design · 27 December 2026** · [Implementation plan](17a-actor-implementation.md) · [Standards and research](17b-actor-evidence.md) · [Decision cases](17-actor-cases.json) · [Español](../es/specs/17-actor-extensions.md)

Install a separate application on top of litek8s to govern what people, SaaS services and agents can do. A small site should be able to run a private service, delegate one task, review a proposed change and account for its cost without a cloud account. Removing the application must leave a working Kubernetes cluster.

This spec defines the behavior of **enrolled** actors. The [actor access discussion](actor-access.md) gives the use cases, alternatives and standards behind it. Spec 17 governs where the two differ. The [actor qualification record](../spec17-qualification.md) distinguishes experimental extension tests from outstanding controls. See the [cluster results](../spec16-qualification.md) separately. Production guarantees remain proposed.

Use synthetic inventory to test the contracts. The [first real application](17a-actor-implementation.md#governed-development-pilot) takes a development agent from a scoped repository read through isolated tests to a reviewed pull request. litek8s is the primary runtime. Keep the same actor contract when replacing the runner.

## Start from the effect

Ana asks an agent to reserve three units of SKU-42 at West for order R-17. A warehouse manager must approve. A useful system can tell Ana who owns the agent, which data it can send where, how much it may spend and why it stopped. If the inventory service commits and the reply is lost, the next operator must be able to recover without reserving six units.

| Premise | Design consequence | Observable failure |
| --- | --- | --- |
| Software cannot accept ultimate responsibility. | Every service and agent has a verified human owner throughout its active life. | An ownerless worker can still dispatch. |
| Authority comes from a specific relationship. | Separate ownership, delegation, permission to use an actor and permission to perform an operation. | Sharing an agent shares its creator's access. |
| A caller can choose another client. | Check the same business action at every usable path to the effect. | HTTP succeeds after MCP refuses the same action. |
| Individually permitted actions can combine into a forbidden effect. | Check sources and cumulative limits across operations and children. | A helper publishes a summary of private stock. |
| The component controlling a resource can enforce its limits. | The host controls isolation, the gateway limits routes, the connector controls dispatch and the application controls its records. | A manifest claims isolation that the node cannot supply. |
| A remote effect and a local database commit can fail independently. | Persist intent, reserve once and reconcile by stable operation ID. | A timeout triggers a second write or releases an uncertain charge. |
| Every resident component costs memory and adds failure modes. | Share processes where trust permits. Make every extension removable. | An unused feature adds a watch or a failed extension blocks unrelated workloads. |

## Deployment and trust boundaries

Install `litek8s-actors` as an independently released Rust binary in its own OCI image. The smallest [in-cluster deployment](17c-actor-components.md#what-stays-running) runs one coordinator Pod with a private Service, persistent journal, actor API and MCP endpoint. People, agents and services can use it without a Kubernetes account. No actor code, identity store or tool registration is required in the Kubernetes API server or `litek8s mcp`.

```text
Actor clients ──► Actor API / MCP ──► Coordinator ──► Private journal
                                          ▲
                              assignments │ observations
                                          ▼
Cluster clients ──► Kubernetes API ◄── Runner (scoped identity)
                          │
                          ▼
                    Trusted Job ──► Gateway ──► Connector ──► App
```

**Deploying Pods requires access to the litek8s Kubernetes API.** In the execution profile, the `litek8s-actors` runner takes an approved assignment from the coordinator and uses its own scoped ServiceAccount to create and manage the Job. litek8s creates, schedules and runs its Pods. The runner verifies their identity, reports status and handles cancellation and cleanup. The optional [SaaS installer](17c-actor-components.md#saas-integration-levels) uses a separate identity for approved Deployments and Services.

The coordinator and agent workloads receive no Kubernetes API credentials. Management alone can operate without a runner. A protected call goes through the connector, which obtains permission from the coordinator. Provider payloads and keys stay out of the Kubernetes API.

| Owner | Sole responsibility and default | Boundary when replaced |
| --- | --- | --- |
| litek8s | Kubernetes authentication, RBAC, admission, scheduling, Pod identity, runtime, host network controls, quotas and cleanup | Kubernetes APIs and advertised worker capabilities. No knowledge of group mandates, model prices or approval queues. |
| Coordinator | Serve the actor API and MCP in one process. Resolve identities and enforce the configured authorization checks. Manage the catalog, inbox, operations, budgets and events. | Sole writer to a private SQLite database on persistent storage. No Kubernetes API credentials or upstream application keys. |
| Runner | Reconcile approved assignments, register Job and ServiceAccount UIDs before activation, verify the effective Pod and clean up. Use the Kubernetes API through a replaceable client library. | Authenticated assignment API. Namespace-scoped Kubernetes permissions. No authority to approve, change policy or spend. |
| Gateway | Shared [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) for TLS, identity checks, traffic limits and routing. | Independently deployed on the bridge. Cannot authorize a send or access the journal. |
| Connector | Private adapter for an approved action. Turn the exact authorized request into one provider call and return verified evidence. Own proposal, claim, dispatch and reconciliation. | Accept only authenticated, request-bound traffic. Limit upstream secrets and actions to its trust domain. |
| Application with native integration | Authorize tenant, object, fields, version and business invariant in the same transaction as the effect. Record the operation ID and receipt. | A typed API or a reviewed adapter with equivalent controls. Reject a protected route if a broader path remains available. |
| Operators and integrations | MCP, automation and an optional CLI use the same caller-scoped decisions. A management UI belongs in a separate project. | [Default and replacement options for all 16 responsibilities](actor-access.md#component-map). No extension reads another component's private database. |

Use modules inside the coordinator for logic that needs one transaction. Use separate processes for distinct trust domains, credentials or scaling needs. Third-party plugins run as unprivileged containers or remote services over authenticated interfaces. No dynamically loaded code in the API server or worker. No mandatory mesh, per-Pod proxy, message broker or new Kubernetes resource type. A future GitOps adapter may reconcile declarative configuration through the same API. Keep approvals, live leases and spend in one authoritative journal.

**Operator workflow.** Select a profile and supply identity sources, endpoint and secret references, trust roots, adapters and local limits. Add the target cluster identity and namespace bindings when enabling execution. Preflight reports required versions, privileges and the proposed changes before installation. Enroll a verified human owner through a separately authenticated, single-use invitation and require acceptance before enabling requests. Installing the application grants no actor role. Keep recovery usable with the extension offline. Expose effective access, owner, pending reviews, cost and authorized stop operations through the API. Explain refusals without exposing another tenant's records.

### Deployment trust and tenancy

- **Standard.** Trust the cluster infrastructure. Separate operator and actor credentials. A host administrator who can replace the coordinator or mount its volume can still subvert it. Restrict workload creation, exec, port forwarding, secrets and backup access.
- **High assurance.** Place the coordinator, journal, keys and independent evidence under administration separate from the workload cluster. Require independent acknowledgment before protected sends. A compromised cluster could forge observations or read a guest. Require independently verified execution and attestation for guarantees that depend on that host. Refuse those operations without sufficient proof.

Start with one organization per deployment. Scope every record, key lookup, uniqueness constraint, cache, queue, event, quota and restore to a verified tenant from day one. A namespace alone cannot establish tenancy. Qualify shared hosting separately with independent identity, policy, keys, administrators and recovery per tenant.

In both profiles keep recovery custody independent. Treat prompts, tool output, headers and tenant input as untrusted. Disclose unmanaged routes before enrollment.

### Separate access even with one sign-in

| Boundary | Authority | What it grants |
| --- | --- | --- |
| Cluster | [litek8s authentication](../auth.md) and Kubernetes RBAC | Kubernetes verbs on cluster resources, including calls from the cluster MCP server. No actor role or approval rights. |
| Actors | Actor enrollment, configured policies and current grants | Tenant-scoped operations through the actor API and MCP. No kubeconfig, Kubernetes impersonation or permission to apply arbitrary manifests. |
| Workload execution | Operator-installed runner with its own ServiceAccount | Run approved Jobs in dedicated namespaces and manage only assigned Pods. It never passes a Kubernetes credential to an actor or acts as a generic cluster proxy. |
| Application lifecycle | Separately authorized installer or Helm adapter | Deploy approved applications in designated namespaces. Access to an existing external release requires its own grant. |

**Example.** Ana can approve an inventory request with no cluster access. Ben can operate the cluster without seeing Ana's inbox through the actor API. If Ana also maintains the cluster, grant each role explicitly and audit it in its own system. Removing her cluster binding leaves her actor grant unchanged. A verified suspension of her identity at the shared issuer affects both systems according to their own refresh and revocation bounds.

Reuse a compatible identity provider where one exists. For sites adding self-hosted OpenID Connect (OIDC), [Rauthy is the default](17c-actor-components.md#identity-provider-storage). Local certificate enrollment remains available without an identity server.

A site may use different identity sources or the same [OpenID Connect issuer](17b-actor-evidence.md#published-interfaces-and-guidance). Give the cluster and actor clients separate registrations, audiences, consent and credential stores. Each system maps verified issuer and subject independently. A pairwise subject may differ between clients. Never join identities by email or copy Kubernetes groups into actor roles automatically.

For federated access, use distinct resource audiences for the actor API and MCP. Each accepts only its intended access tokens. Reject ID tokens, cluster credentials and tokens spanning these resources. Configure the issuer to prevent combined cluster and actor audiences. The [cluster audience check](../../src/kube/token_auth.rs) accepts a list containing its client ID. If issuance cannot be separated, use a different issuer or separate certificate trust roots. Never forward the caller's token to the other system.

### Pod management

The **litek8s cluster administrator** retains full Kubernetes access to every workload and Helm release record, including those hidden from `litek8s-actors`. Only the administrator can bring an existing Pod under actor management, change its access level or take it back. Use the cluster administration interface even when the actor service is offline. Neither the service nor an actor can grant itself access. Cluster administration alone grants no actor approval rights.

| How a Pod enters the cluster | Initial access for `litek8s-actors` |
| --- | --- |
| Created by the service within an approved assignment | Automatic `fullControl` for the lifetime of management. Include Pods created through a verified Job or Deployment controller chain. No manual grant per replica. |
| Created elsewhere, including by a direct Helm install | `none`. The administrator may grant `readOnly` or `fullControl` for a selected Pod. This grants no access to sibling Pods, the controller or the Helm release. |

`readOnly` permits viewing, listing and watching the selected Pods. `fullControl` adds editing (`patch`, `update`) and deletion (`delete`), subject to Kubernetes validation and admission. Check the requesting actor's permissions on each operation and renew approval for changes to the approved plan. Neither mode grants shell access or logs. For a lasting change to a controller's desired state, require separate authority over that controller. It can replace a deleted Pod.

**Handoff.** Record the administrator, cluster, namespace and Pod UIDs, tenant, human owner, old and new access, reason and grant revision. Require accepted ownership before enabling control. Changing management does not transfer business ownership or rewrite `ownerReferences`. An explicit downgrade or removal overrides automatic enrollment for that UID, including after restart. Reinstatement requires a fresh administrator grant.

**Removal means `none`.** Leave the Pod running. Never delete, restart or uninstall it as part of removal. Block new actions and queued cleanup, close watches, clear cached views and reconcile operations already sent. If a controller could still replace or delete the Pod on the service's behalf, require a separate controller handoff or narrower authority before confirming removal. The administrator chooses whether to include future replicas. Preserve restricted audit evidence. See [Kubernetes permissions](17c-actor-components.md#kubernetes-permissions) and [handoff tests](17a-actor-implementation.md#pod-handoff-tests).

### Helm releases installed directly

A Helm install against the litek8s control plane grants `litek8s-actors` **no visibility or control**. Apply this to existing and future releases, including those installed by a person who also administers actors. The [node worker](../../src/kube/node_authz.rs) still runs assigned Pods. Its credentials and observations are never an actor discovery feed.

Only the cluster administrator can share a specific release with an actor tenant. Use a separate, revocable grant per installation. A shared login, namespace membership, chart label or permission to call the application cannot create that grant. The grant sets the maximum access. Check the individual actor's current rights and approvals on every read or action.

| Access | What the actor service can do |
| --- | --- |
| Hidden (`none`, default) | Receive no release inventory or workload access through the release. An independent Pod grant covers only that Pod. Omit it from API and MCP discovery, searches, counts, events, telemetry and caches. A guessed identifier gives the same response as an absent release. |
| Read-only (`readOnly`) | Show approved metadata, revision, health and redacted status for that release. No changes, reconciliation, exec, raw values, manifests or credentials. |
| Full control (`fullControl`) | Add approved lifecycle operations for that release, including upgrade, rollback and uninstall. Require accepted human ownership and the normal action checks. No general cluster access, unrelated resources or authority to expand the grant. |

Require a new explicit grant to increase access. On downgrade, expiry or revocation, block new disallowed operations, invalidate cached views and close affected streams. Preserve restricted audit evidence and reconcile any issued operation. Removing access never uninstalls the release. See [cluster-side enforcement](17c-actor-components.md#helm-release-access) and [verification](17a-actor-implementation.md#helm-release-isolation-tests).

## The authorization contract

Every record has a tenant, immutable ID and revision. Use verified issuer and subject for people, cluster and namespace UIDs for placement, and live workload identity for execution. A tenant can span namespaces. The site administrator binds them explicitly. Names, model aliases and session IDs never prove identity.

| Record | Required facts and rules |
| --- | --- |
| Actor and ownership | Type, trusted identity, one primary human owner, acceptance, validity and revision. Include platform services, root actors and automatically created children. A human may pre-accept a bounded child template. Validate every instance. |
| Parents and grants | Require at least one restrictive parent by default. Register and review tenant roots explicitly. Reject cycles. Each grant names issuer, recipient, source, actions, objects, fields, conditions, audience, limits, expiry and remaining depth. Delegation requires both use and delegation rights. Further delegation is off by default. |
| Usage and mandate | Independent rights to discover, invoke, inspect, edit, share, delegate and administer. A group mandate names a group, authorized triggers, actions, data, destinations, budget and expiry. Require a named human manager or human delegate at each directing group level. |
| Action and review | Versioned input and output schemas, effects, target revision, data policy, provider bounds, approver eligibility, quorum and expiry. A question supplies information. Access creates a grant. Approval satisfies one review requirement. |
| Run and attempt | Run, initiator, represented person or group, usage grant or mandate, actor version, deadline and shared budget. Each attempt has a new identity, workspace, monotonically increasing generation and expiring lease. |
| Operation and evidence | Stable operation ID, intent digest, dependency revisions, decisions, approval records, dispatch claim, reservations, receipts, outcome, settlement and cleanup. Keep an append-only history alongside current state. |

### Invocation and execution rights

Check who can invoke the operation and whose rights authorize its execution separately. Pin the mode in the reviewed action catalog. Bind it to the proposal, grants, reviewer display and receipt. Never change modes to rescue a denial.

| Mode | Required authority | Example |
| --- | --- | --- |
| `delegated` (default) | The represented party can perform and delegate the action. The agent has a complete grant within its own limits. | Ana delegates a reservation for West. |
| `service` | The caller can invoke a specific function for this object. The service or agent has its own explicit grant for the implementation and its own restrictive parents. Enforce both paths, the caller's data restrictions, permitted result fields and shared limits. | An employee asks payroll for their own payslip. Payroll can read the underlying records. The employee cannot choose another employee, query the database or inherit that credential. |

An invocation grant never confers the service's underlying permissions on a child or caller. Reject a generic command, URL or query under a narrower function grant. A direct grant outside an actor's restrictive boundary still needs the existing exception procedure.

### Parent roles

Record each relationship and its scope explicitly. Apply all assigned roles when a parent has more than one. Interpret existing untyped parents as `restrictive`. Reject unknown roles, cycles and removal of the last restriction without reviewed root registration.

| Role | Effect |
| --- | --- |
| `restrictive` | Intersect the current limits of every restrictive parent. A parent may also issue a grant where separately authorized to delegate. |
| `delegating` | Supply a complete scoped grant. Require the issuer's current use and delegation rights. No automatic permission to combine grants. |
| `supervising` | Exercise only named oversight powers such as pause or revoke. No automatic data access, approval, execution or delegation. |

A development parent may grant a repository read and a testing parent may grant an isolated test. Combining them requires explicit approval of the workflow, data transfer and cumulative effect. Each step still needs one complete grant and every applicable restriction. Never splice a verb from one grant onto another's resource. Recheck dependencies and shared budgets at each step. Treat adding or removing a role as a parent change.

### Who decides and who records the decision

Configure authentication, sources of facts and authorization independently. One product may provide all three. Use the same actor IDs, operation contract and enforcement path for every combination.

- **Identity provider.** Authenticate a person or service and establish who controls the credential. Map the verified issuer and subject to an enrolled actor within a tenant. For a running agent or service, verify its workload and attempt separately. A directory can nominate an owner. Only a verified human can accept.
- **Fact sources.** Use only explicitly mapped, current attributes such as team membership and authentication strength. Honor token scope and audience restrictions. A role or group claim is input to a permission check. It cannot establish consent, parentage or a right to delegate.
- **Policy decision.** The coordinator evaluates [CEL and Cedar natively](#native-policy-languages). Prefer CEL Policy YAML for new checks. A qualified external authorizer can own any explicitly assigned permission check. Ask separately about accepting ownership, using an actor, performing an action, delegating it and serving as a reviewer. Eligibility to review never counts as a vote.
- **Coordinator.** Determine the complete set of required checks. Verify accepted human ownership, tenant isolation, each parent’s assigned role, the exact grant chain and any separately sponsored exception. Recheck eligibility, enforce separation of duties, count votes, consume approvals and reserve shared limits at issue. Record evidence even when another system decided every permission. The application still enforces its own object and business rules.

### Assign each permission check once

For each tenant, actor type, versioned action, resource scope and named check, select exactly one authority in reviewed configuration. The starter catalog explicitly assigns every check to CEL Policy YAML. Validate policies and inputs against the versioned schema. An external assignment replaces only the named check. It can cover every configurable check if the provider supports them all. Additional independent restrictions remain mandatory. Keep cross-cutting prohibitions explicit when moving a rule. Reject gaps, ambiguous mappings and unsupported conditions before activation. A caller cannot choose the evaluator.

**Example.** Ana asks the support agent to reserve three units at West. A company provider may decide whether Ana can reserve those units. If it cannot evaluate agents or delegation, a Cedar policy can check Ana’s delegation rights while a separate CEL rule checks the support agent’s permission to act. The coordinator checks that the grant exists, each required parent permits the action, the owner is active, review is complete and budget remains. A provider that can only check warehouse membership supplies that fact. It cannot authorize the quantity.

Require every mandatory check to allow. A denial blocks the action. Timeouts, missing or stale evidence, an unsupported request and evaluation errors block it as `unavailable`. Never switch to another authority on a failed check. A request may be `pending` if the caller may ask for access or review. It carries no execution authority. Recheck before dispatch. Record the check, authority, mapping revision, subject, decision, freshness and reason. Include the policy revision and determining rule IDs when available. Require revision evidence wherever the resource needs it.

See the [provider combinations](actor-access.md#make-authority-explicit) and [configuration example](17c-actor-components.md#assigning-policy-checks).

### Shared policy input

The coordinator builds a [`v1alpha1` input](17-policy-input.schema.json) for each named check from the same verified operation snapshot. Both engines use the same facts. The version selects the schema. Expose four policy variables.

| Variable | Source and meaning |
| --- | --- |
| `principal` | The subject whose permission is being tested, with tenant-scoped `type`, immutable `id` and current attributes. Evaluate each required restrictive parent and relevant grantor separately. |
| `action` | Exact versioned catalog ID, such as `inventory.reserve@1`. Resolve protocol aliases before the check. |
| `resource` | Verified target `type` and `id` plus the fields and preconditions required for this action. Check the ID against the tenant and the resolved target. |
| `context` | Verified `tenant`, named `check`, authenticated `caller` and canonical `arguments` including defaults. Bind `initiator`, `actingFor` and `workload` separately when applicable. A change of principal never changes the caller. |

Pin a schema for each action and check that extends the base, declares the allowed attributes and rejects unknown fields. Validate the full input before selecting a branch. Reject caller-supplied identity or permission facts. Verify tenant, provenance, freshness and revisions independently of structural validation. Rebuild inputs at dispatch. Keep credentials out of policy data.

CEL receives typed records and the action string. Cedar receives principal and resource entities, `Action::"<action>"` and a context record. Pin entity type and ID mappings in the catalog, isolate tenants and load only verified relationships. Map an array to a Cedar set only for a declared unordered collection with unique values. Reject mappings that lose information before activation. See the [warehouse input](17c-actor-components.md#assigning-policy-checks).

### Native policy languages

Use **[CEL Policy YAML](https://github.com/cel-expr/cel-policy)** for new local checks. It combines Common Expression Language (CEL) expressions into named rules. Choose **Cedar** for existing policy sets or when entity hierarchies and explicit prohibitions make a permission easier to review. The coordinator runs both evaluators in process. Each reads its own format directly.

For each local check, the reviewed catalog binds one `authority` to a `format`, versioned source and input schema. Keep these settings outside the policy document. Reject missing or incompatible bindings, duplicate keys and unsupported fields before activation. Never infer the format from the content or retry with a different parser.

| Authority | Catalog format | Input and decision |
| --- | --- | --- |
| `cel` | `cel-policy-yaml` (default) | One upstream YAML policy with a `name` and `rule`. Evaluate `match` entries in order, using the first matching output. Support scoped, lazy `variables` and nested rules. |
| `cel` | `cel-expression` | One CEL expression as shorthand for a rule with a single unconditional output. |
| `cedar` | `cedar-text` or `cedar-json` | A Cedar policy set in source text or [Cedar JSON](https://docs.cedarpolicy.com/policies/json-format.html). Validate against the Cedar schema. Allow only when a `permit` matches and no `forbid` matches. Otherwise deny. |

**CEL decision contract.** Type-check the entire policy before activation. Require one non-optional `bool` result. Use an unconditional final output such as `output: "false"` to cover unmatched requests. Reject optional, aggregate or other non-boolean decisions. Only `true` allows the check. `false` denies it. The [warehouse examples](17c-actor-components.md#assigning-policy-checks) show how to express one check in either language.

### Decision and reason

Declare each check’s `kind` in the reviewed catalog. A `grant` tests only whether ordinary rights exist. A `restriction` tests a mandatory condition. Keep prohibitions in separate restriction checks so a missing grant cannot hide one. Reject ambiguous classifications before activation. Record one [decision and reason](17-policy-result.schema.json) per check with the checked principal and evidence.

| Decision | Reason | Mapping |
| --- | --- | --- |
| `unavailable` | `invalid_input` | Required facts are missing, malformed or unverified. An empty verified collection is valid. |
| `unavailable` | `stale_evidence` | Facts have expired or the available revision is too old. |
| `unavailable` | `timeout` | The check exceeds its deadline. |
| `unavailable` | `evaluation_error` | Evaluation fails, exceeds its cost limit or produces any Cedar error diagnostic, even alongside a permit. |
| `unavailable` | `invalid_result` | The authority returns no result or a malformed one. |
| `deny` | `prohibited` | A Cedar `forbid` matches, even alongside a permit, a restriction fails or the provider confirms an explicit prohibition. |
| `deny` | `missing_grant` | Only for a `grant` check with complete, current evidence. CEL returns `false`, Cedar matches neither a permit nor a forbid, or the assigned provider confirms the absence of a grant. |
| `deny` | `unclassified_denial` | A provider refuses without enough evidence to distinguish absence from prohibition. A bare external `false` is final for this request. |
| `allow` | `granted` | CEL returns `true`, Cedar allows or the assigned provider explicitly allows this check without errors. |

**Combine checks.** Keep every result for the selected path. Report the first applicable row in the table, regardless of evaluation order. A missing required result counts as `invalid_result`. Only unanimous success satisfies the permission checks. The coordinator still enforces ownership, review and shared limits.

**Sponsorship.** The ordinary request stays denied. The coordinator can offer a separate request only if ownership and all required parents remain valid. At least one grant must be missing and every failure must be `missing_grant`. All restrictions must pass and policy must explicitly allow an exception request for that exact gap. Only then does the coordinator assign `true` to `mayRequestException`. Otherwise it assigns `false`. This flag grants no execution rights. Recheck the [independent sponsor, new grant and review](#evaluate-in-this-order) before dispatch. Never infer eligibility from a boolean, a message or an approval.

Record the check kind, authority, format, evaluator version, policy and schema revisions with the decision. Review changes of format or language under the [current rules](#govern-changes-to-authority). Compare the proposed rule against recorded cases before activation. Keep the active revision if validation fails.

### Govern changes to authority

Use the same request, review and evidence machinery to change who can act. Keep the following controls inside the coordinator. They apply to API clients, administrators and any directory integration.

Choose the governance profile at enrollment. It applies to the whole site independently of whether a task represents a person or group.

- **Organizational** (default). Enforce independent reviewers and the configured quorum for sensitive operations. Deduplicate people across logins. Insufficient reviewers block the operation.
- **Personal** (explicit single-user installation). Let the owner confirm an agent proposal or bounded policy edit only where current policy permits it. Require fresh phishing-resistant authentication in a separate human session. Label the record `owner_confirmation` and show the absence of independent review. It contributes no independent vote. Operations requiring independence, including sponsored exceptions, stay unavailable without the required people.

Changing profiles requires review under the active rules and invalidates affected approvals. Never downgrade because a reviewer is missing. Require organizational governance before sharing a personal installation. To switch, use a preconfigured enrollment rule to verify a second person who can review only the transition. Activate their ongoing rights separately.

- **Preview the effect.** Show who gains or loses access, affected descendants, data destinations, spending limits and pending work. For example, sharing Ana's agent with Support may add 30 callers. It grants none of them Ana's private history or personal credentials. List any additional execution rights as a separate change.
- **Approve the change under the current rules.** Require an independent authorized human for changes that widen delegation, change who can approve or relax a guardrail. Bind approval to the exact proposal and current revision. A proposed policy cannot authorize its own installation. Recheck before activation and invalidate affected decisions. A rollback is a new recorded change.
- **Review and retire access.** Assign a reviewer and due date to sensitive grants and mandates. Require explicit renewal or suspend them when due. Review earlier on changes to ownership, employment, parents or group scope. Immediately block affected new actions on loss of required authority. Track in-flight effects through reconciliation. Record who decided, why, the before and after revisions and when enforcement took effect.

A site may use an existing identity governance system such as [midPoint](https://docs.evolveum.com/midpoint/features/current/object-governance/) for organization-wide ownership and [access reviews](https://docs.evolveum.com/midpoint/features/current/). Verify the scope, source and freshness of each imported decision. A review of a standing role cannot approve a specific payment or API call. These are project choices informed by [NIST AI RMF governance guidance](https://airc.nist.gov/airmf-resources/playbook/govern/).

### Evaluate in this order

1. Verify caller, workload where applicable and tenant. Check an active, accepted human owner for every managed service and agent on the selected path, including all required parents, platform dependencies and the target service. A missing owner suspends dependent work even when the executing agent has an owner. A trusted directory or locally enrolled human identity must establish that the owner is a person. Require their authenticated acceptance. A Kubernetes username alone is insufficient. Protect the first installation with an operator-controlled enrollment step and an independent recovery credential.
2. Select the represented person or group, purpose and catalog execution mode. Verify usage rights and caller scope. For delegated execution require the represented party's delegation. For service execution verify both the invocation and the service grant. Group work requires an explicit mandate and authorized trigger. Never pool members' permissions or switch paths after refusal. Promotion and demotion change who may use the actor. Private history, credentials, ownership and execution rights stay separate.
3. Resolve a catalog action and compare the whole request against a complete grant chain. Ordinary delegation is bounded by the **intersection** of all required restrictive parents' current rights, the issuer's delegable scope, each grant and the child's duties. Preserve inherited conditions, approvals, deadlines and aggregate budgets. Refuse cycles, missing dependencies and scope comparisons the adapter cannot prove.
4. Enforce platform, tenant, data destination, workload and application restrictions. An explicit denial is final. If ordinary authority is missing, prefer having an authorized person act under their own identity. The child may act only when policy explicitly permits an exception and an independent sponsor who can perform and delegate that exact operation issues a separate grant. Bind the exception to the child, sponsor, exact proposed effect, reason, payer, ceiling and short expiry. Apply all shared limits. Recheck the sponsor at dispatch. A requester or sponsor cannot also fill an independent review slot, even through another login. If there are too few independent people, show the operation as unavailable. Approval alone cannot supply missing rights. Flag **Exceeds parent access**, notify parents and security, restrict it to one use and forbid onward delegation. No exception waives ownership or mandatory controls.
5. Combine [permission decisions and reasons](#decision-and-reason). An external [AuthZEN decision](https://openid.net/specs/authorization-api-1_0-final.html) contributes a boolean check. Only the coordinator determines workflow state. Report a reason with `deny`, `unavailable`, `pending` or `allow`. Only `allow` can proceed. Recheck dependencies at dispatch.

**Change and revocation.** Version membership, ownership, grants and policy. Losing any required parent suspends dependent access. Changing a parent set requires new grants. Restoring a relationship never revives a revoked grant. Extra rights acquired later never widen an existing grant. Invalidate affected descendants, cached decisions, streams and queued work. Check overlapping group paths before reporting a demotion complete. [OAuth token exchange](https://www.rfc-editor.org/rfc/rfc8693.html#section-2.1) does not supply this propagation.

### Successors and autonomous children

A time-limited oversight delegate leaves ownership unchanged. For a planned transfer, commit authorized handoff and verified acceptance atomically. A verified successor may accept in advance for named actors, a precise trigger such as confirmed departure and an expiry. Preapprove under current governance. At the trigger recheck the evidence, successor's eligibility, consent and ownership revision. Commit exactly one successor, fence the former owner's leases, preserve attribution and reauthorize pending work. Signing out, a directory suggestion or an outage cannot trigger a transfer.

If the owner is lost and no valid handoff can commit, suspend affected actors, revoke leases, stop work safely and alert operators. Preserve independent containment, reconciliation and reassignment. Never continue ownerless.

Allow agents to create temporary or persistent children from a versioned template with accepted human ownership. Authorize creation, prompt changes, model and tool selection, budget allocation, onward delegation, replacement and retirement separately. Default to temporary children without onward delegation. Enforce depth, total descendants, concurrency, lifetime, compute and spend across the tree. Reserve capacity atomically before creation. Replacement fences the old identity and preserves consumed limits and unresolved charges. Require renewed approval outside template bounds.

### Authority across a task

**Identity and freshness.** Link verified aliases to one person for ownership, quorum and separation of duties. If independence cannot be established, do not count a second vote. Use prior actors in an exchanged token for audit only. Consult the current grant graph. For each required external fact record its source, revision if available, observation time and maximum age. Invalidate on verified revocation. A detected update gap or expired evidence requires resynchronization before dependent operations can proceed. An older event cannot restore access. No local lease may outlive the earliest expiry of its required evidence.

Bind each protected object version to the minimum policy revision it requires. If a replica is behind, consult the authority or refuse. If revisions are incomparable, require a resource-side check with equivalent ordering guarantees. Local revocation is ordered against the claim. Display upstream delay separately from any remaining local lease time.

**Data and intent.** Only authorized control inputs may change a task's purpose, actions, destinations or limits. Tool results can supply validated data, never policy, credentials or a reviewer. The first profile tracks sources for the whole attempt. It cannot observe which bytes a model used.

- Start with the sources of the inputs, workspace and any restored context. Before releasing a protected read, the connector must durably add its source and restrictions to the attempt. A read that needs this record cannot use an offline grant. Block delivery if the record fails.
- Accumulate restrictions by intersection. Recheck current source permissions on reuse and at claim. Serialize changes to this set with claims. Bind the claim to the exact outbound content or immutable references. Summaries, artifacts and messages carry the accumulated restrictions to recipients and children before access. Ignore any narrower source list asserted by the model.
- A forecast read followed by a public catalog read still bars export to inventory. Restarting cannot clear that restriction. Only a clean attempt without inherited data starts empty. If inputs can bypass the connector, include every accessible source or block export when that set is unknown. Any relaxation requires a separately authorized, audited transformation.

**Cumulative consequence.** For R-17, allow at most three units across operations, including children and uncertain outcomes. Use the same limit key per tenant, order and item across sessions and protocols. The application also checks the limit on every write path. Show the reviewer the original goal, cumulative effect, sources, actual recipient, maximum charge, reversibility and changes since last review. Require fresh phishing-resistant authentication for sensitive approvals. Allow correction without approval. A changed purpose invalidates the old proposal. Reconciliation stays available.

### Oversight and alerts

Assign [oversight](17f-actor-oversight.md) to a person, a rules service in an ordinary container or an AI agent. Scope observation, reporting, intervention, recovery and request review independently. Start with detection and alerting. A verified response rule may pause one attempt. A quiet history never grants permission.

Reuse [notification routes](17g-notification-routes.md) across cluster monitoring, actor health and oversight. Each component selects its own channels, email addresses, phone numbers, Slack destinations and backups. Sharing a schedule grants no access to the underlying events.

## Interfaces and consistency

The following names define the proposed `v1alpha1` contract. Authenticate every request. Derive tenant and identity from verified context. Scope each client creation key to tenant, authenticated initiator, executing actor, represented subject and logical method across transports. Require a key for creation and an expected revision for changes. Identical retries return the existing result after access checks. Reusing a key with different content or writing a stale revision returns a conflict.

**Management clients.** Serve the versioned HTTPS API under `/v1alpha1` and [Streamable HTTP MCP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) at `/mcp` from the coordinator. Paths in the table are relative to the API prefix. Both transports call the same authorization and operation handlers in process. Authenticate at each entry point. Verify MCP origins and credentials on each request. Do not proxy MCP through the cluster or forward an MCP bearer token to the REST endpoint.

Expose `access_preview`, `operation_propose`, `request_get` and `operation_get` to authorized MCP clients. Proposing cannot trigger dispatch. Keep human approvals, assignments, claims, receipts and cluster tools out of MCP. Limit internal interfaces to the corresponding service identities. An optional [stdio adapter](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) for local clients uses scoped actor credentials and the same tool restrictions. Never load the user's kubeconfig.

Human-only approvals require a separate authenticated API call by the reviewer, with the exact request revision and intent digest. Require fresh evidence of the specified assurance for sensitive decisions. Neither an MCP confirmation nor a successful login counts as consent. An optional CLI may submit this call under the reviewer's own identity. Keep management usable without the CLI or a bundled UI.

| Caller and interface | Contract |
| --- | --- |
| Administrators and owners · `POST /actors`, `POST /ownership/{id}/accept` | Stage a proposal with a verified owner candidate and allowed template. Only acceptance by that human or a matching prior acceptance can activate it. Record the accepted scope, revision and any conditional succession terms. Bind children to template and ancestor reservations. |
| Clients · `POST /access/preview` | Explain invocation and execution rights, parent roles, missing checks, eligible reviewer roles and estimated limits for the caller. No durable grant or approval. |
| Clients · `POST /operations`, `GET /operations/{id}` | Submit action version, target, expected version, arguments and purpose reference. Return operation ID, verified identity, digest, dependencies and effective constraints. When review is pending, include the request ID and next eligible role within the caller's scope. Submission alone never issues permission to send. |
| Clients · `POST /runs`, `GET /runs/{id}` | Select an approved actor version, profile, environment revision when applicable, inputs, purpose, limits and deadline. Return the run ID, current attempt, effective runtime, differences from the approved plan, request references and cleanup status. Never accept a raw Pod spec. |
| Reviewers and requesters · `GET /requests`, `GET /requests/{id}` | Scoped inbox and review evidence. Return the exact effect, digest, revision, changes since prior review, payer, ceiling, expiry, exceptions and available actions. Redact unrelated data. |
| Reviewers · `POST /requests/{id}/decisions` | Authenticated answer, approval, refusal or grant decision with request revision and reviewed digest. Enforce separation of duties, unique reviewers, expiry and any human-only rule. A callback or MCP confirmation alone cannot approve. |
| Operators · `POST /actors/{id}/changes`, `POST /runs/{id}/cancel` | Preview and apply ownership, succession, parent roles, sharing, child lifecycle, suspension and grant changes through policy. Cancellation fences the attempt before cleanup. Return blocked, in-flight and confirmed results separately. |
| Runner · `GET /assignments`, `POST /attempts/{id}/observations` | Scoped cursor, assignment revision, template digest, deadline and generation. Report observed identities, runtime, conditions and cleanup. Reject stale generations. Re-list on cursor loss. |
| Connector · `POST /operations/{id}/claim` | Authenticate the connector and bind the normalized request, workload and attempt. Recheck authority. Only a committed `issued` result can authorize the winning call to send. A duplicate can inspect status but never acquires another send right. |
| Connector · `POST /operations/{id}/receipts` | Authenticate the evidence source and match tenant, provider account, operation and digest. Deduplicate within that tenant and provider account by receipt ID. An identical replay is inert. Quarantine conflicting or mismatched evidence without changing balances. |
| Reconciliation · `POST /operations/{id}/close` | Require separate authority to close an unresolved operation. Ask the connector for final evidence under the original key. A timeout leaves the outcome unknown. |
| Observers · `GET /events` | Scoped, ordered cursor with replay and gap detection. Redact before export. Deduplicate by tenant and event ID. Analytics cannot authorize or settle spend. |
| Operators · `GET /integrations` | Report governance, trust and audit profiles, actor placement, SaaS integration level, enforced limits, selected providers, local or remote placement, health, required permissions and disabled capabilities with reasons. Redact endpoint secrets and restrict results to the caller's scope. |

Use `202` with a status reference for pending work, `403` for a refusal, `409` for changed intent or revision, `429` for exhausted limits and `503` for unavailable required checks. Include a stable reason code and correlation ID. A retry may read existing state but cannot replay a claim credential. Never treat a transport timeout as evidence that nothing happened.

### One operation across clients

The first protected inventory action uses HTTP. Agentgateway terminates TLS, validates the projected identity, limits traffic and routes to one private connector. Strip caller-supplied identity headers. Use mutual TLS. Require a fresh, signed assertion addressed to the connector that binds the workload, route, method and request digest, or verify the original token within the same gateway trust boundary with equivalent request binding. Reject replay, substitution and unsigned identity headers. The connector checks the live assignment and final target. It alone holds the upstream credential. If that identity binding cannot be demonstrated, block the route. A gateway precheck never spends an approval.

1. The client sends the typed action and a stable `requestKey` in the JSON body. The connector creates or retrieves the operation through the coordinator. No separate client call is required. A lost initial response can be recovered by repeating the same proposal with the same key.
2. For a pending review return HTTP `202` with `{"operationId":"op41","status":"pending"}` and no provider call. Authenticated status reads never trigger execution. To proceed after approval, submit the same action and key with the returned `operationId`. Treat the ID as a continuation reference outside the keyed proposal body. Match the stored key, operation and intent. Neither identifier grants access. Recheck the current caller and attempt. Return existing state on a duplicate, even after a lost claim response.
3. The later MCP adapter for executing business actions carries these fields as declared tool arguments and returns the status object in [structured tool content](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) with its serialized text equivalent. Map the envelope to the negotiated revision. Pending business review never asks the model to approve. Changing transport cannot mint another operation.

### What the reviewer approves

Canonicalize validated inputs after applying defaults using [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785.html). Reject ambiguous fields. Keep two records.

- **Reviewed intent.** Digest the tenant, operation, actor and version, initiator and represented party, purpose and version, action and schema, arguments, immutable inputs, target and precondition, destination, payer, limits, expiry and exception terms. Show the same effect to the reviewer. Bind the approval to that digest and the matched authority, including ownership assignments, parent roles, execution mode, governance profile, grant and mandate identities, source restrictions and review rule.
- **Decision evidence.** Record the actual revisions, freshness and reviewer eligibility at review and again at claim. Recompute against current facts, including the attempt generation. An unrelated policy edit may pass if the same authority, effect and review requirements provably remain. Loss of rights denies, missing evidence blocks and changed intent or a changed basis for approval requires fresh review. Never silently switch grants or carry approval across an ownership transfer, parent change or new quorum.

### The commit boundary

1. Persist the proposal. A routine permitted read may use a bounded local grant where the allowed revocation delay and source tracking permit. Sensitive reads, paid calls and writes require a fresh claim.
2. **Default path.** In one journal transaction recheck authority, lease and approvals, enforce uniqueness, reserve aggregate quantity and money, consume the approval, mark the claim `issued` and append the audit event and export record. Only after commit may the winning connector receive permission to send. Never keep the transaction open over a network call.
3. **Optional independent acknowledgment.** When required, replace step 2 with two transactions. First commit only a reservation and audit request, locking the approval to this operation. No send permission exists. Verify the independent acknowledgment of this reservation and intent. In the second transaction recheck all conditions and the deadline, use the existing holds and commit the approval consumption, issuance and audit records from step 2 together. Cancellation, revocation or timeout before issue can atomically cancel the reservation, invalidate the approval and release both holds. Reject a late acknowledgment. Record issuance separately.
4. The winner matches the actual outbound request, uses the stable operation ID at the provider and sends at most once within validity. Disable transparent retries. A committed revocation blocks a later issue. After issue, attempt containment, but treat a lost response, crash or cancellation as `unknown` until proven otherwise. This includes a crash before the connector received permission. Never reissue on lookup or expiry.

### Resolve an uncertain effect

The synthetic inventory service serializes execution and authorized `closeIfAbsent` on the same unique tenant, provider account and operation ID. Both require the original digest. The write commits the effect and receipt together. Closing returns that receipt if the write won. Otherwise it commits a durable marker guaranteeing zero effect and zero charge. Every late write must reject the closed ID. Repeat closes return the same evidence. Preserve markers across restores for as long as a late send or replay is possible.

A missing lookup result proves nothing. Keep both holds until verified evidence permits settlement. A final effect without final usage settles quantity only and keeps the money reserved. Record `billing_pending`. Accept a distinct final usage receipt linked to the verified effect and settle each dimension once. A verified zero-effect, zero-charge marker releases both. A provider lacking atomic close or equivalent final evidence cannot offer automatic recovery from absence. Escalate for reconciliation without freeing capacity or blindly retrying. Reversal is a new operation.

The inventory recovery API must also list receipts and closure markers by authorized tenant and provider account, with a stable snapshot cursor and verifiable end position. [Restore checks](17a-actor-implementation.md#recover-beyond-the-backup) must find operations missing from the backup.

Track decision, dispatch, outcome, billing and cleanup independently. For example, cancellation can coexist with a completed write, pending invoice and deleted Pod. Returning success from Kubernetes cannot establish a business effect. The [decision cases](17-actor-cases.json) pin the expected externally visible behavior.

## What the site can enforce

| Profile | Execution and containment | Release condition |
| --- | --- | --- |
| Rehearsal | Local coordinator, synthetic identities, deterministic clock, simulated providers and disposable state | No cluster mutation, credentials for real providers or external effects |
| Management only | One coordinator Deployment and private Service with real actor credentials, API and MCP | No cluster client, runner, connector or gateway required. Disable execution and dispatch. Enabling them later requires fresh authorization. |
| Trusted task | One administrator-approved image, one restricted OCI Job, temporary ServiceAccount and workspace, resource limits, deadline and no general API token | First live target. Single Linux server with enforcing RBAC, bundled IPv4 crun and the shared bridge route. Trusted code only. |
| SaaS | Private Deployment and Service, authenticated ingress, revision identity, data and backup policy. Declare the [integration level](17c-actor-components.md#saas-integration-levels) for each route. | Use native integration for the inventory trial. Qualify outbound enforcement for long-running Pods separately. |
| Untrusted task or plugin | Dedicated microVM per attempt with verified host, boot assets, image, storage, network interface and destruction | Block until [Spec 15](15-bundled-microvm-pods.md) and [16j](16j-agent-runs.md) prove isolation and revocation on that exact runtime. A signed interpreter can still run untrusted input. |

**Agent environments.** [Choose isolation from what can execute](17d-agent-environments.md). The container or microVM and external services must enforce the entire grant with the harness removed. Derive the harness configuration and model-visible tools from the same plan after verifying those controls. Refuse excess access even when the harness hides it. Editing a patch, testing it and publishing it require separate decisions.

### Where an actor runs

| Enrollment | Evidence and enforcement |
| --- | --- |
| Managed agent | The runner verifies the actual workload and host controls. Permit only operations whose requirements the observed environment satisfies. |
| Externally managed agent | Enroll the agent, human owner and external identity, including a laptop, remote cluster or hosted worker. Require fresh execution evidence from an approved verifier for any runtime-dependent claim. Otherwise limit access to operations enforceable at the actor API, gateway or destination. |
| External caller | Authenticate the caller for explicitly exposed operations. No managed workload identity or inherited rights. An agent or service invoking as such must still have a verified responsible human in this tenant. |

Record the boundary in the preview and evidence. A remote client can request a managed build without receiving cluster credentials. Do not claim control over its local files, internet access, spending elsewhere or shutdown. Revocation blocks our routes. Report remote termination as unconfirmed until independently observed.

Target litek8s first. Keep assignment, evidence, cancellation and cleanup independent of Kubernetes in the coordinator. A runtime adapter for upstream Kubernetes, standalone Linux or an external provider must prove each advertised capability. Each adapter qualifies separately.

**Trusted Job integration.** The [current route](../../src/kube/egress.rs) is opt-in. A plain [trusted Job](../agents.md) has ordinary networking. Its shared route requires a dedicated administrator-controlled namespace, distinct from the [isolated profile](16c-namespace-isolation.md) that currently blocks gateways. Only the runner may submit the approved template there. Grant it no ability to set namespace policy, change a route or grant itself access. Preflight the actual Job, effective Pod, worker guard and gateway listener before enabling an upstream.

Keep the TLS endpoint on the server's configured bridge for this profile. Deploy the gateway independently on the host with that binding. A remote upstream can sit behind it. A generic Service address is not a substitute for a qualified endpoint. The [host guard](../../src/kube/agent/netpol.rs) must hold before process start and during outages. Cover direct IP, translated Services, DNS, metadata, unsupported network families and existing flows. [NetworkPolicy rules are additive](https://kubernetes.io/docs/concepts/services-networking/network-policies/#the-two-sorts-of-pod-isolation) and cannot alone impose this upper bound.

Before unsuspending the Job, register the cluster, namespace, Job and ServiceAccount UIDs, run, generation, attempt, image digest and route. Mark the attempt unready. Until the runner independently verifies the effective Pod, owner, guard and assignment, allow authenticated readiness checks only. Return `503` while waiting and retry only that read within the deadline. Never claim or send while unready.

Bind one verified Pod UID permanently to the attempt. Even a [single-completion Job can start twice](https://kubernetes.io/docs/concepts/workloads/controllers/job/). A token arriving first cannot choose the Pod. Refuse a different UID, fence ambiguous assignments and require a new attempt after containment.

The gateway checks the binding, issuer, cluster-specific keys, signature, validity and exact audience `litek8s.dev/agentgateway`. Match the [projected claims](../../src/kube/sa_token.rs) and [signed route, run, attempt and Job UID](../../src/kube/egress.rs) to that assignment. Obtain cluster and namespace UIDs from trusted enrollment and live observations. Use trusted signing keys and live runner observations without a gateway kubeconfig. A profile requiring [TokenReview](https://kubernetes.io/docs/concepts/security/service-accounts/#authenticating-service-account-credentials-in-your-own-code) needs a separately authorized verifier and explicit audience checks. It still needs current attempt checks. Reject missing or stale evidence. The 600-second projection is a credential lifetime, never permission to continue for 600 seconds after revocation.

**Sender identity.** The projected token remains a bearer credential. A valid copy can be replayed while the Pod is live. Limit this profile to the trusted synthetic trial. Where token copying is in scope, require independent proof of possession of a key bound to the attempt and verify it at the gateway. The Job credential terminates there. For OAuth-protected MCP use the [HTTP authorization profile](17b-actor-evidence.md#protocol-and-accounting-profiles) with separate upstream credentials.

**Containment during failure.** Fence an expired attempt at the gateway, storage and runner before replacement. Stop accepting new protected operations on loss of authority. Require independent expiry at every enforcement point. A disconnected runner may leave a process alive. Mark it unconfirmed until host evidence proves cleanup. Do not promise a maximum stop time for a profile without a local mechanism to enforce it.

## Replacement contracts

Use the [opt-in integration table](17c-actor-components.md#opt-in-integrations) to select a built-in module, separate adapter or existing service. A library ships only in a reviewed extension build. A service has its own identity and human owner. Record which facts it supplies, which decisions it can veto and whether it can cause an external effect. Do not grant a read-only integration the credentials to dispatch.

Keep `allow`, `deny` and `unavailable` distinct at an adapter boundary. Each required check for the selected grant path must explicitly allow it. Record a missing ordinary grant separately from a mandatory prohibition. Only the former can be addressed by a new sponsored request. Missing or stale facts, evaluation errors and timeouts block dispatch. Record the adapter revision and reason. The coordinator alone can place an eligible operation in review. An error never becomes a request for an exception.

Each adapter advertises interface version, supported operations and protocol revisions, identity and revocation behavior, eligible destinations, enforced bounds, streaming, cancellation, receipt lookup, atomic close, recovery listing and idempotency. The operator pins approved versions and verifies claimed capabilities against the same cases. Missing required semantics block that route. Pin alpha versions exactly. After stabilization reject incompatible major versions, ignore only optional additions and never drop a required restriction during translation.

For a native integration use its public discovery mechanism plus a pinned mapping. For a custom adapter expose `GET /capabilities` over mutual TLS. Bind the endpoint identity, allowed tenants, action versions and secret references in operator configuration. Adapter advertisements can narrow that policy only. Give each call a deadline, bound response sizes and queues, and isolate outages per route. Allow retries of lookups. Never retry a dispatch from a generic transport policy.

| Integration | Required behavior |
| --- | --- |
| Identity and policy | Verify people using trusted client certificates or federated OIDC and bind workload identity to the attempt. Assign checks to CEL, Cedar or a qualified external authorizer. Authenticate service calls to that provider independently. Preserve verified ownership, delegation bounds, independent approvals and hard limits locally. |
| [Agent harness](17e-harness-adapters.md#one-worker-contract) | Manage context, model requests and tool calls. Accept a filtered catalog for this attempt. Keep credentials for providers, approval decisions, enforcement, accounting and authoritative audit outside the harness. |
| API, MCP and A2A | Resolve HTTP, gRPC and MCP to the same business operation. Filter discovery and recheck actual arguments, server and schema. Authorize resource reads, elicitation, task updates, callbacks, artifacts and child grants separately. Keep approval outside the conversation. Bound fan-out and depth. |
| Models and usage | Pin alias resolution to an approved model revision, region, features, data policy and price. Partition session and cache state by tenant, subject, rights and model. Switching routes requires revalidation. Never silently transfer history. Tool proposals reenter authorization. |
| Spend and capacity | Reserve integer currency units, requests, tokens and bytes across all ancestor limits, including retries and child agents. Separate rate, concurrency and local CPU, memory, storage and time limits. Keep native usage and normalized input, output, reasoning, cache reads and writes with inclusion rules. Missing values stay unknown. Reject hard limits with no enforceable maximum. |
| Data and secrets | Check origin, reader, destination, purpose and retention on each transfer. Default to ephemeral memory. Use encrypted storage and scoped secret references. Strip caller credentials before injecting upstream credentials. Never give provider keys to a Job. |
| Evidence and operations | Correlate Kubernetes audit, decisions and provider receipts by operation. Export sequenced, signed checkpoints to independent storage. Require independent acknowledgment before sending when local tampering is in scope. Keep content out of the journal and diagnostic exports. Alert on gaps, privilege changes, unknown charges, lost containment and resource pressure. |

### Audit levels

| Level | Retained evidence |
| --- | --- |
| Essential (default and minimum) | Tenant, actor chain, owner, mode, grants and policy revisions, decisions, approvals, operation and attempt IDs, times, destinations, costs, receipts, outcomes and cleanup. |
| Detailed | Add redacted command and tool metadata, model revisions and artifact references subject to source restrictions. |
| Forensic | Separately authorize specific inputs and outputs before capture. Store encrypted content outside the journal with distinct keys, restricted readers and audited access. Put only an opaque reference in the journal. |

Exclude credentials and private model reasoning at every level. Require a purpose, retention period, deletion policy and allowed readers per tenant and data class. Verify redaction before storage. If required capture cannot be safe, block the operation. Otherwise omit unsafe optional content and record the omission. Preserve essential records needed to prevent replay and reconcile outstanding effects.

### Transport and signing keys

Track negotiated transport protection for each hop and inventory certificate, token, artifact, audit and backup keys separately. Prefer hybrid TLS 1.3 under [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html). Refuse fallback on required routes. Qualify post-quantum signatures, key rotation and verification of old evidence independently under the [migration policy](actor-access.md#security-and-operations). Report unprotected hops.

## When to change litek8s

Start with the public API, then configuration, then an external adapter. Bring a **general mechanism** into litek8s when only the host or server can enforce it, or a matched trial demonstrates a material improvement in footprint, performance, reliability or operational simplicity. A broadly useful feature can qualify if it removes duplicated privileged work for multiple workloads. Document the rejected alternative, trust boundary, disabled cost, upgrade behavior and rollback. Keep business decisions in the extension. Keep actor endpoints, policy, ownership, approvals, budgets and billing in the external binary even when a generic core change is justified.

| Candidate | Evidence that justifies a core change |
| --- | --- |
| Workload binding for Deployments | Ordinary Kubernetes observations cannot safely bind a rolling revision to a restricted route. Extend [16i](16i-egress.md) with verified owner UIDs and lifecycle checks for general workloads. Never disguise a Deployment as a Job. |
| Worker-enforced expiry or VM TAP control | A disconnected node can keep using local resources beyond the promised limit, or traffic can leave outside the protected path. Enforce expiry and interface rules at the worker before enabling the affected profile. |
| Revocable access to selected objects | An external adapter cannot prevent name reuse, close a revoked watch or fence a conflicting write. Consider an opt-in API server check on object UID and grant revision, with stream cancellation. Keep administrator selection and actor policy outside that check. |
| Compact assignment observation | Measured repeated reads or watches dominate memory or API load after external batching and caching. Compare a scoped, versioned read-only projection with the external baseline. |

Each addition must remain opt-in, preserve Kubernetes behavior for unrelated workloads, have independent tests and expose support before use. No new resident timers, watchers or processes when disabled. Changes that fail these criteria stay external or the dependent feature remains unavailable.
