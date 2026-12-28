# Spec 17g · Shared notification routes

**Proposed · 28 December 2026** · [Cluster alerts](../observability.md) · [Actor oversight](17f-actor-oversight.md) · [Example route](17-notification-route.yaml) · [Español](../es/specs/17g-notification-routes.md)

**Share the routing logic. Configure delivery per component.** A node outage, a stalled actor runner and a security incident can follow the same escalation schedule while reaching different people through different channels. Each source keeps its own evidence, permissions and incident state. Sharing a route never gives the actor service a feed of cluster alerts.

## Setup and control

**Default to existing delivery.** Keep [`AlertRule` and `AlertReceiver`](../observability.md) for cluster alerts. Let actor health and oversight publish through the coordinator's journal and event export to the same approved notification backend with separate credentials. Reuse its address book, schedules, retries and acknowledgment when supported. The router is a role that backend can perform. The base installation adds no routing service, database or UI.

1. **Choose** a component, event and existing receiver or route. For a single destination offer a one-step preset. The operator supplies only the authorized destination reference if the component and event are already selected.
2. **Preview** the effective match, masked recipients, fallback, missing capabilities and changes from the active revision. Send nothing. Offer a separate synthetic test for that binding.
3. **Enable** the reviewed revision. Show the last delivery, next escalation and failures. Allow authorized operators to mute with expiry, change contacts, disable or roll back one component without editing the shared schedule. Audit every change. Muting notifications leaves detection and enforcement active.

Use the owning system's API for changes, with the same checks for any CLI. Keep cluster receiver administration with the cluster administrator. A single webhook can qualify for delivery without supporting human acknowledgment. Offer only proven capabilities. Add a thin adapter for a missing capability before considering a separate sender.

## One route, independent publishers

The operator publishes a reusable route with named stages, deadlines and acknowledgment rules. The [sample configuration](17-notification-route.yaml) binds three components to `critical-on-call`. It illustrates the proposed router and cannot be applied to Kubernetes.

| Component | Initial notification | Follow-up at 2 and 5 minutes |
| --- | --- | --- |
| `node-health` | Infrastructure duty email | SMS and then a call to the infrastructure responder |
| `runner-health` | Operations Slack channel | Operations email and then SMS |
| `transfer-oversight` | Security email and private Slack channel | SMS and then a call to the security responder |

**Component settings.** An authorized administrator binds a publisher, scope, component, event kind and severity to a route. For each stage, including backup and final escalation, choose the channels and exact destination references. Each reference resolves within that component's address book to a verified email address, SMS number, voice number, Slack workspace and channel, or approved endpoint. Store provider credentials separately. Multiple components from one publisher may have different bindings.

Validate every required stage and reject ambiguous matches. No implicit global contacts. Reuse a contact group only by explicit grant. If a destination is missing or revoked, expose the delivery failure and use only that component's authorized fallback. Never borrow another component's recipients. Preview, test, revise and roll back one binding without changing the others.

### Inputs

| Publisher | Input to the router | Source of truth |
| --- | --- | --- |
| Cluster monitoring | A scoped [`AlertReceiver` webhook](../observability.md) carrying Alertmanager v4 JSON, for example `KubeNodeNotReady` | litek8s evaluates rules, silences and resolution. Unmanaged workloads stay in the cluster's administrative domain. |
| General `litek8s-actors` monitoring | Runner unavailable, journal full, gateway unhealthy, costs above threshold or a stale event stream | The authorized site or tenant monitor owns the alert. A check outside the actor deployment detects a complete outage. |
| [Oversight](17f-actor-oversight.md) | Opened, escalated or resolved incident with an opaque reference | The coordinator owns evidence, holds and recovery. A pending approval can use a separate, quieter route. |

**Deployment.** Keep ordinary cluster alerting usable on its own. Existing webhook, ntfy and Telegram receivers continue to work. For shared delivery, use an existing on-call service or a small optional sender with a durable queue, independent of the actor coordinator. Run one per trust domain, with separate stores or instances where administrators cannot share custody. No per-workload sidecar or mandatory change to litek8s. Keep an independent fallback for router failure and an external heartbeat check for site failure.

**Access.** Authenticate each publisher separately. Resolve scope and component from the authenticated binding and approved source mappings. Ignore caller-supplied routing overrides. Reject unbound kinds, destinations and severities. An actor administrator may select only a route explicitly offered to that tenant. Never grant access to cluster receiver objects, provider secrets, other publishers' traffic or a shared contact directory. Audit route changes and sends in their own scopes. Revoke a binding without disrupting other sources.

## Example escalation

For a critical `transfer-oversight` incident the [example route](17-notification-route.yaml) uses these configurable deadlines. Resolve primary and backup to verified, opted-in contacts. Check that a shared channel's audience is authorized. Bypass an implicated responder. Routine notices can respect quiet hours. Critical routes need continuous coverage.

| Time without acknowledgment | Action |
| --- | --- |
| Immediately | Email the primary responder and post to the approved private Slack channel. |
| 2 minutes | Send the primary responder an SMS. |
| 5 minutes | Call the primary responder with a short recorded message. |
| 10 minutes | Call and email the backup responder. |
| 15 minutes | Mark the episode unacknowledged and contact an independent operator route once. Prevent routing loops. |

Advance early if every channel in a stage definitively fails. A retry, repeat notification or restart never resets the clock. Stop unsent pages on authorized acknowledgment or verified resolution. A severity increase starts a fresh escalation under the new severity. Delivery failure never blocks immediate containment.

An authenticated responder can acknowledge one episode at the router or through an authorized source integration. Record who, when and which revision. An answered call may reach voicemail. Provider success, a chat reply or a link preview cannot confirm human acknowledgment. Acknowledgment only stops paging. A [cluster silence](../observability.md#silences-and-acks), incident resolution, release of a hold and a business approval each require separate authority in the owning system.

## Delivery contract

1. **Normalize at ingress.** Parse each alert in a [cluster webhook batch](../../src/obs/notify.rs) independently. Use publisher, scope, component, `fingerprint` and `startsAt` to distinguish episodes. For actor alerts use publisher, tenant, component, event kind and stable episode ID with monotonic revision. Coalesce repeats within that identity. Ignore stale reopenings and late resolutions of older episodes. Never group by alert name alone.
2. **Protect the payload.** Cluster webhooks can carry labels and annotations. Terminate them at a trusted cluster-side filter when the router is outside that boundary. Forward only approved fields. Render fixed templates with severity, opaque reference and instructions for opening the authenticated source. Omit sensitive details from subject lines, channels, lock screens and voicemail. Publishers cannot supply arbitrary URLs, contacts or message bodies.
3. **Schedule durably.** Persist the episode, route and component binding revisions, stage, recipient reference and pending sends before acknowledging ingestion. Actor publishers commit an outgoing event with the source change. Keep stable delivery IDs, bounded retries with backoff and independent quotas per publisher, including SMS and call spend. Recheck bindings, eligibility and episode state before each send. Reconcile uncertain delivery where supported. Show uncertainty and avoid blind paid retries.
4. **Report outcomes.** Distinguish queued, provider accepted, delivered if known, failed, uncertain, human acknowledged and source resolved. Authenticate [provider callbacks](https://www.twilio.com/docs/usage/webhooks/webhooks-security), reject replays and match them to the delivery. An exhausted budget or unavailable provider must be visible through an independent path. Provide a dry run showing permitted channels and timing. Explicit delivery tests use synthetic data and a designated test contact.

**Delivery audit.** Link each attempt to the source event. Record the component, matched rule, route and binding revisions, masked destination, time, provider reference, outcome and reason for sending, suppressing, retrying or escalating. Record who changed the route or acknowledged the episode and why. Return only a scoped delivery reference to the source. Preserve [the oversight timeline](17f-actor-oversight.md#explain-what-happened-and-why) without exporting unrelated cluster details.

## Adapters and qualification

Reuse [authenticated HTTPS webhooks](../observability.md) or [TLS email submission](https://www.rfc-editor.org/rfc/rfc8314.html). Add [Slack](https://docs.slack.dev/messaging/sending-messages-using-incoming-webhooks/), [SMS](https://www.twilio.com/docs/messaging/guides/track-outbound-message-status) and [voice](https://www.twilio.com/docs/voice/api/call-resource) via interchangeable adapters or an existing paging service. Keep secrets with the sender. A shared [Alertmanager](https://prometheus.io/docs/alerting/latest/alertmanager/) can group and route alerts. Assign one system to own each escalation schedule.

Run the [integration trials](17a-actor-implementation.md#oversight-trials) with a fake clock and local receivers. Prove cluster delivery while the actor service is stopped, verify independent acknowledgment across publishers and exercise fallback before enabling paid channels.
