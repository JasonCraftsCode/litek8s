# Spec 17f · Oversight and incident response

**Proposed · 28 December 2026** · [Actor design](17-actor-extensions.md) · [Implementation plan](17a-actor-implementation.md#oversight-trials) · [Test cases](17-oversight-cases.json) · [Español](../es/specs/17f-actor-oversight.md)

**Oversight is an assignment that a person, service or AI agent can hold.** Its first job is to detect unsafe actions, warn the right people and limit harm. Start with a human on call and a few deterministic rules in the coordinator. An ordinary container running custom logic or heuristics can use the same interface. No model, privileged sidecar or new litek8s daemon is required.

## First working setup

Run `service/watch` in an ordinary container under its own enrolled service identity and human owner. Assign it to `agent/support` in one tenant. Let it read that actor's redacted logs, monitoring events and policy denials, report a finding, notify the configured responder and cancel **only the affected run**. No Kubernetes token, shared volume, host log mount or access to the other actor's session is needed.

Use the existing runner and gateway bindings to associate log entries with a verified actor, run, attempt and Pod UID. Filter at the trusted source and deliver allowed entries or scoped references through `GET /events`. Recheck access when a reference is opened. Drop ambiguous entries. Never authorize from log contents or labels. Treat a match in untrusted text as a lead. Verify the underlying event before acting.

This is the first release test. Additional supervisors, AI analysis, automatic review and multi-stage paging are optional.

## Set up an existing actor

1. **Choose who watches what.** Select a person, registered container service or agent and a scope such as the support team, one run or a managed workload. Show its effective access, missing signals and human owner.
2. **Choose a rule and response.** Start with a preset such as repeated blocked transfers, unexpected workload changes or unusual spending. Preview sample findings in `observe` mode. Select a [component notification route](17g-notification-routes.md#setup-and-control) and enable `alert`. Enable `contain` only for named, tested interventions.
3. **Review and enable.** Show the exact data, recipients, permitted actions and expiry. Authorize the change through normal grant review. Inspect the last event, coverage, active holds and audit trail. Allow authorized operators to test, narrow, pause, revoke or restore a previous configuration. A rollback rechecks current rights. Disabling supervision stops new interventions and preserves outstanding holds and evidence.

Use the same setup for all three actor types. An existing rules service can run heuristics in its own language. A human needs only the scoped inbox. An existing agent uses its normal harness and tool permissions. The default needs no new actor type, deployment, model call, database or separate management interface.

## One incident, three participants

A support agent may read stock for West. It tries to send the result to an unapproved destination. The gateway rejects the transfer immediately, even if nobody is watching.

1. A **rules service** counts distinct denied transfers for that attempt. In this example the third in 60 seconds opens one incident. The coordinator verifies the recorded denials and, under an explicit response policy, pauses new dispatches for that attempt. The stock service and other users continue working.
2. An optional **AI agent** groups related tool requests, compares them with the approved purpose and cites the events that led to its recommendation. It sees redacted fields and cannot contact the destination, change the rule or clear the pause.
3. The **on-call human** receives a short alert, checks the evidence and decides whether to cancel the run or request recovery. If the cause was a configuration error, record the correction and require fresh authorization before work resumes. Acknowledging the alert keeps the pause in place.

Any one of these actors can monitor independently. A person can report a concern directly. A container can run without an AI assistant. Multiple observers may cover the same target without acquiring each other's permissions.

## Assign authority explicitly

Give each assignment an ID and revision, tenant, supervisor identity, accountable human, purpose, covered actors or workloads, allowed sources and fields, response limits, recipients, escalation deadline and expiry. Require the usual owner acceptance, parent limits and delegation checks. A group rotation resolves to current authorized people. Promotion to group use never expands monitoring automatically.

| Permission | What it permits |
| --- | --- |
| Observe | Read selected logs, metrics, events or incident evidence. Grant each data class separately. |
| Report and notify | Submit evidence and recommendations. Send redacted alerts only to preconfigured recipients. |
| Intervene | Request a named, bounded action against a verified target. Give pause, cancellation and session revocation separate grants. |
| Recover | Release a specific hold after review. Require an independent authorized person for security holds. |
| Review requests | Decide only the review steps explicitly assigned by the action policy. This permission is off by default. |

A supervising relationship alone grants none of these permissions. The monitored actor cannot choose its reviewer, change coverage, suppress evidence or lift its own hold. Audit changes to the supervisor's grants, rules, image or model revision and alert routes. Send changes and loss of coverage to an independent recipient. Ignore incident notifications as inputs to the rule that produced them.

## What can be observed

| Subject | Useful evidence | Boundary |
| --- | --- | --- |
| Human or service account | Verified sign-in and session events, grant changes, unusual approval patterns, repeated denied requests | Only enrolled activity from authorized providers and governed interfaces. Keep the initiator, represented person and executing service distinct. No desktop recording or general user profiling. |
| Agent or SaaS service | Requested and actual tool, MCP, API and model calls, destination class, cumulative spend, delegation, receipts and policy denials | Compare the operation with the approved purpose and budget. An agent's account of its own behavior is untrusted. |
| Container or microVM | Pod UID, container ID, restart, image drift, resource spikes, blocked connections and optional process events | Report exactly which signals the runtime supplies. Host metrics cannot establish what ran inside a guest. Require a qualified guest source for guest activity. |

Use the [litek8s audit log](../audit.md) and [metrics and alerts](../observability.md) where enabled. A trusted cluster-side adapter filters records **before** they enter the actor system. The cluster administrator controls enrollment. Hidden Pods and Helm releases contribute no events, counts or identifiers. `readOnly` permits only approved observations. Changing a workload requires `fullControl` and a separate response grant. Removing a Pod ends observation and pending interventions for that UID. Never follow a reused name.

Start with [Kubernetes audit metadata](https://kubernetes.io/docs/tasks/debug/debug-cluster/audit/). Strip query strings, credentials, raw prompts, command arguments and payloads. For deeper Linux visibility, optionally consume selected [Falco events](https://falco.org/docs/concepts/event-sources/) through the same filter and track [dropped events](https://falco.org/docs/concepts/event-sources/kernel/dropped-events/). Keep host sensor privileges outside supervisor containers. Publish coverage, blind spots and retention to affected users. Restrict, audit and expire access to evidence and derived summaries.

## From observation to response

1. **Verify the source.** Authenticate the producer. Record tenant, source, event ID, sequence, occurrence and receipt times, subject, operation, run, attempt generation and workload identity where applicable. Link each finding to evidence and a versioned rule or analysis. Deduplicate retries and multiple audit stages for the same action. Never use a caller-supplied target or log text as a command.
2. **Triage.** A heuristic, resource spike or model recommendation can raise an alert. Require a preauthorized deterministic rule over independently verified facts for automatic containment. A missing or stale required source blocks dependent actions and automated reviews until resynchronized. Optional source loss raises a coverage alert. Silence never proves safety.
3. **Notify.** Persist the incident and delivery work together. In the authenticated inbox, tell eligible owners and responders what happened, what was stopped, what remains uncertain and when to respond. Route around an implicated recipient. Retry failed delivery, group repeats and escalate unacknowledged incidents to a named backup. Rate limits must preserve the first alert, severity increases and the evidence. Delivery failure cannot prevent containment.
4. **Contain.** Recheck target identity, assignment revision, response policy and incident state. Serialize the hold with the dispatch claim in the coordinator journal. A winning hold blocks new claims. If a claim won first, preserve its reservation and reconcile the receipt. A pause cannot undo a sent request or stop local CPU work. Record requested, applied and verified outcomes separately. Route workload stops from the actor system through the runner's normal checks. Never automatically delete data, disable a person globally or rewrite cluster privileges.
5. **Recover.** Record the reviewer, reason, corrective action and verified outcome. Resolve only the selected hold. Other holds survive, including across restart. At the review deadline escalate outstanding holds. Never resume on timeout, grant expiry or a quiet period. Revalidate all dependencies and issue a fresh attempt when the old one was fenced.

## Reuse the actor system

Represent supervision as a versioned assignment using existing grants. An incident is a correlated view of journal events, requests and outcomes. Reuse the [actor API](17-actor-extensions.md#interfaces-and-consistency) and its access checks.

| Task | Existing mechanism to reuse |
| --- | --- |
| Configure or withdraw | Access preview and `POST /actors/{id}/changes`. Apply ownership, scope, expiry and revocation as for other grants. |
| Observe | `GET /events` with an authorized cursor, runner observations and existing cluster alerts. Recheck scope on replay. |
| Report and investigate | Register a typed finding as a catalog action through `POST /operations` or MCP `operation_propose`. Link the verified evidence to the timeline and inbox. Treat suggestions as data. |
| Intervene and recover | Use existing policy checks at claim, suspension, `POST /runs/{id}/cancel` and runner cleanup. Handle recovery through the existing review workflow. |
| Review | Use `POST /requests/{id}/decisions` with normal independence, revision and assurance checks. |

Limit new logic to the assignment preset, correlation of evidence, mapping rules to permitted responses and any missing attempt-level hold check. A missing pause capability must appear in preview. Never silently substitute cancellation. Keep analysis and notification delivery outside the claim transaction. Supervisors receive no direct journal, cluster or provider credentials.

## Explain what happened and why

Use the existing append-only journal and evidence export. Give each observation, decision and effect a stable ID and link it to its cause, assignment revision and run. Record time, tenant, verified caller, represented actor, target and generation, authority, evidence references, policy or rule revision, **reason code and plain-language explanation**, requested action and observed outcome. Record the values that mattered, such as the measured count, threshold and time window. Require a reason from human operators. Store an AI recommendation with its cited evidence and model version. Never require private model reasoning.

Include assignment changes, log access, coverage gaps, rejected proposals, decisions to take no action, alerts, retries, acknowledgments, overrides and recovery. Show before and after values for configuration and permission changes. Bind the decision record to the authorized state change in the same transaction. If the record cannot commit, refuse new privileged actions and automatic approvals. Keep existing enforcement and independently audited emergency controls available.

**Example timeline for one run**

| Event | Reason and evidence |
| --- | --- |
| Gateway refused transfers A, B and C | The destination fell outside the approved West stock lookup. No data was sent through this route. |
| Supervisor requested cancellation | `denial_threshold`. Rule revision 4 counted three distinct denials in 60 seconds. Assignment revision 7 permits cancellation of this run. |
| Coordinator blocked new work | `cancel_authorized`. The current attempt matched. One earlier operation still awaits a receipt. |
| Security received an alert | The component's critical route selected the security inbox. A responder acknowledged before the SMS deadline, so the sender skipped SMS. |
| Runner verified termination | The assigned Pod UID stopped. The earlier operation remains `unknown` until its receipt is reconciled. |

Authorized reviewers must be able to reconstruct this sequence without live access to the supervisor. Preserve signed checkpoints and audit evidence access. Apply field redaction and retention to the timeline. Mark gaps explicitly and never infer successful containment from an accepted request.

## Reaching a human

Use [shared notification routes](17g-notification-routes.md) for incidents, coverage gaps and review requests. Share the escalation schedule with cluster and actor health alerts. Configure channels, contacts and backups independently for each component. Acknowledgment stops paging for that episode. It cannot release a hold, silence a cluster alert or approve work.

## Optional automatic review

Keep automatic approval disabled by default. A separately authorized reviewer service may satisfy a machine-eligible step for an explicitly listed low-risk request, such as one read of non-sensitive stock totals at West. Require positive proof of the exact action, fields, target version, purpose, limit, expiry and current authority. Bind the decision to one request revision and digest, record the rule and recheck at claim.

A good history may help prioritize review. It never establishes permission. Missing evidence, an unresolved relevant incident or a changed request prevents automatic approval. Preserve denials and required human votes. Exclude self-approval, privilege changes, exceptions, external publication and destructive actions. An AI recommendation cannot count as a human decision.

## Evidence behind the design

- [NIST SP 800-61 Rev. 3](https://csrc.nist.gov/pubs/sp/800/61/r3/final) connects detection, response and recovery. Test notification failure and safe recovery alongside detection.
- [OWASP guidance on excessive agency](https://genai.owasp.org/llm2026/llm032026-excessive-agency/) supports bounded tools, graduated intervention and human review for consequential actions.
- The [misuse monitoring benchmark preprint](https://arxiv.org/abs/2610.07089) distinguishes identifying a harmful sequence from noticing it in time. Measure whether a finding arrived before the first preventable effect, alongside missed incidents and false alarms.
