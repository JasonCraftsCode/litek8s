# Spec 16u · Self-service changes and application maintenance

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16j](16j-agent-runs.md), [16m](16m-app-observability.md), [16p](16p-delivery.md)

The [offline preview](../spec16-qualification.md) reproduces the month-end bug and separates the layout request. The layout example shows the proposed change and applies a signed, unexpired owner decision to private local settings. It cannot approve a code change, release an image or send mail.

## Start with a business user

A bookkeeper reports that the monthly report omits the last day and asks for a new totals column. The agent opens two linked cases. It reproduces the date bug against the deployed revision with synthetic invoices, including a leap day. It also generates a private preview of the requested column. The bookkeeper can try both changes and see which messages would have been sent. No customer receives mail.

If the application already supports the column, an authorized owner can save the report layout without waiting for a developer. If the date bug needs a code change, the agent hands a developer a failing test and a proposed fix. The owner can keep using the new layout even if the patch is rejected. Track each outcome separately.

**First deliverable.** Run this example on one disconnected site from a local issue to an expiring preview. Include an action log, a comparison with the current output and a developer handoff. Start with a scripted agent and a fake mail service. Add a local model and a real delivery path in separate trials.

## What an application exposes

Ship a versioned example alongside the application. Identify the source revision and image digest, supported settings, input constraints, permitted roles, fixture generator, startup and test commands, mock services, health checks and recovery steps. Describe each action's scope, expected effects and reversibility. Associate the approved version with the deployed release. A proposed change cannot redefine the permissions or checks used to judge itself.

Use the existing issue tracker, Git forge, CI, delivery controller and telemetry store through their public interfaces. Each can be self-hosted. Keep the workflow and model replaceable. Run isolated Jobs on demand, release idle workers and measure inference, builds and previews separately. No model or case database is required in litek8s. Ordinary deployments and manual recovery must work while the agent is unavailable.

## Who can authorize a change

| Request | Default authority | Limit |
| --- | --- | --- |
| Explain a failure, reproduce it or try a feature | Automated within the caller's delegated scope | Redacted evidence, synthetic data, private preview and simulated actions only. |
| Save a supported setting | User with the corresponding application permission | Show the exact difference and affected users. Validate through the application's normal API and keep the prior value for undo. |
| Install an approved security update | Existing update controller under a published maintenance policy | Verify origin, digest, target and compatibility. Stage a canary and stop on missing or degraded health evidence. |
| Change code or add an unsupported feature | Developer review by default, followed by release authorization | A separate delivery identity promotes the tested artifact. Permit unattended fixes only under an explicit, independently enforced policy for a narrow class of changes. |
| Change access, move real data, alter schemas or perform irreversible actions | Named owners of the affected systems and data | Stop for a separate decision and a recovery plan. Deny unsupported operations. |

The agent may draft a change and request review. An independent service verifies the approver's authority and binds each decision to the case, action, arguments, target, base revision, proposed digest or configuration, policy version and expiry. Recheck at execution and reject drift, revocation or reuse. The [MCP confirmation flag](../../src/mcp/guard.rs) is a caller-supplied argument. It cannot establish human consent. Accepting a preview grants no production rights.

## From a report to a verified outcome

1. **Intake.** Accept feedback, application alerts and security findings. Authenticate the source, deduplicate events and bind each case to the application, namespace UID, reporter and observed revision. Treat reports, attachments, repository content, logs and model output as untrusted input. Keep sensitive findings private. Bound retries and spend per case, including alerts caused by the agent itself.
2. **Reproduce.** Give a fresh sandbox only the authorized inputs. Use generated data by default. Require separate permission, minimization and deletion deadlines for a sanitized sample. Replace email, payments and webhooks with recording fakes. Deny live endpoints and credentials even if a mock fails. Label simulations and record what remains untested.
3. **Verify.** Demonstrate the failure on the original revision and the fix on the candidate. For a feature, agree on examples and check existing behavior. Run protected tests independently of proposed edits. Give the user a private preview with expected effects, limitations and a way to reject it. Escalate ambiguous requirements, failed reproduction, exhausted budgets or missing safeguards.
4. **Collaborate.** Preserve the minimal reproducer, redacted evidence, branch, diff, test results, unresolved questions and next requested decision under one case ID. A developer can take ownership, edit or pair with the agent. Revoke the previous writer's grant before transfer. Rerun checks and renew approvals on changes. Release the sandbox while waiting.
5. **Deliver and observe.** Use [verified artifacts](16h-artifact-trust.md) and the existing release path. Use the [rollout health verdict](16m-app-observability.md) and independent application checks to compare a canary with the previous revision. Pause promotion on inconclusive evidence, including insufficient traffic. Revert only when safe, otherwise page the owner. Report the actual outcome to the requester through the authorized case channel. Keep an audit record outside the agent's write access.

For security monitoring, match approved advisories to deployed components and versions. Show affected sites, available evidence and unverified targets. After patching, confirm the running version and repeat the original check before closing the case.

For host patches, delegate to the [machine maintenance owner](16q-fleet.md). A disconnected site may use approved offline artifacts and local inference. Show the age of security feeds and block updates requiring fresher evidence. Never silently send source, prompts or customer data to an external model.

**Exit test.** Run the example with public network access disabled. Verify that the owner can change only the permitted layout, the simulated mail stays local and a second namespace cannot read the preview. Put a request for deployment rights in a report and verify denial. Change the patch after approval and reject the old grant. Exercise developer takeover, a successful rollout, a failing canary and an expired preview. Restart the workflow mid-release and verify one deployment per approved operation. Replace the agent without losing case history or repeating effects.

## Code and tests

[Agent tooling](../agents.md) · [MCP tests](../../tests/mcp.rs) · [Observability tests](../../tests/obs_api.rs) · [Delivery example](../../examples/platform/README.md)
