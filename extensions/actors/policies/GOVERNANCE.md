# Review changes to Support

[Español](GOVERNANCE.es.md) · [Enrollment](../README.md) · [Catalog setup](README.md) · [Request schemas](../contract/openapi.json) · [Issuer credentials](ISSUER.md) · [Retire a tenant](RETIREMENT.md)

Send each request below to `POST /v1alpha1/actors/support/changes` over the private management listener. Authenticate with the participant's pinned certificate. The service obtains the tenant, identity and role from the connection. Changes require independent human assurance less than five minutes old. Use the current grant revision, which is separate from the ownership revision.

## Enroll another management tenant

Set `tenant` and `directoryFile` in the coordinator configuration. The path is relative to that file. Start from [the directory example](directory.example.json) and use the `management` profile. A site with a custom directory can review inventory work. Dispatch and sponsored exceptions are disabled. Only the built-in `shop-8` trial can omit the directory.

Give each tenant a private mTLS listener, actor CA, leaf pins and enrollment database. Use a separate certificate per role. In `tlsConfig`, match each person's `id` and each declared role to a pin in that tenant. Add a distinct `operator` credential. Every person uses a stable `user/…` ID. Duplicate display names are safe, including within one tenant. Never select a reviewer by display name. An optional independent witness requires a dedicated `service/auditor` credential with role `auditor`.

The directory declares one inventory customer, order, revision, SKU, purpose, allowed warehouses and limits. It supplies the initial group memberships and eligible reviewers. It assigns no owners. Invite the owner and obtain explicit acceptance for Support, Stock and Inventory. Inspect `directoryDigest` and the limits during preflight and on `GET /v1alpha1/integrations`. The journal pins this enrollment at startup. Editing the file cannot replace an enrolled site or reset a reviewed change. Use the management route below for subsequent grants, membership and review changes. Adapt the trial IDs in the examples to the enrolled site.

## Inspect, propose and review

1. As the operator, assigned Support owner or eligible reviewer send `{"change":"inspectGovernance"}`. Inspect `revision`, `pending`, `standing`, the parents and current reviewers.
2. As the operator or Support owner, send a proposal. This example uses revision 1. Replace the sample time with Unix seconds in the next 30 days.

```json
{
  "change": "proposeGovernance",
  "revision": 1,
  "reason": "Cover the West inventory shift",
  "amendment": {"type":"sharing","group":"group/support","enabled":true,"expiresAt":1900000000}
}
```

3. Inspect the HTTP 202 response. It shows the proposed change, digest, caller gains and losses including alternate paths, descendants, pending and issued work, limits and destinations. The proposal grants nothing. Only one proposal can be pending at a time.
4. As an independent reviewer authorized by current policy, inspect the stored proposal and send `{"change":"reviewGovernance","revision":1,"digest":"<returned digest>","decision":"approve"}` or use `refuse`. The author, affected beneficiary and Support owner cannot approve their own change. The review window is 300 seconds. A changed digest, stale authority or conflicting impact requires a new review.

To contain exposure immediately, the owner or operator can use `revokeGovernance` with a reason, current revision and a disabling amendment. Review cannot widen access through this route. Expired grants are blocked at use and removed on the next coordinator transaction. Revocation and activation invalidate queued work, reservations and approvals for this actor tree. Cleanup and settlement remain separate. Issued effects keep their holds until reconciled.

## Amendments

| Type | Fields and effect |
| --- | --- |
| `membership` | Set `group`, `human` and `enabled`. Only enrolled humans and known groups are eligible. |
| `sharing` | Set `group` and `enabled`. Sharing grants use of Support. Private history, credentials and execution rights stay separate. |
| `reviewer` | Set `human` and `enabled`. A standing assignment cannot count as a vote. |
| `grant` | Set `principal`, `right` and `enabled`. Human rights are `mayInvoke`, `representedSubjectMayPerform` and `representedSubjectMayDelegate`. Only Support can receive `agentMayPerform`. The enrolled inventory action and object restrictions still apply. |
| `parents` | Replace `parents` with an array of `{id,role,duties}`. Use `restrictive`, `delegating` or `supervising`. Keep Stock restrictive. Only a supervisor can receive `pause` or `revoke` duties. A parent change removes the execution grant and requires a separately reviewed replacement. |
| `mandate` | See the group example below. Revoke with `{"type":"endMandate","group":"group/support"}`. |
| `organizational` | Transition a personal installation under its enrollment rule. |
| `catalog` | Wrap the entire native catalog in the `catalog` field. See the restrictions below. |

For `sharing`, `reviewer` and `grant`, include `expiresAt` when enabling or renewing, and omit it when disabling. A supervisor uses the requester credential and sends `{"change":"oversight","revision":2,"duty":"pause"}` or `revoke` only for an assigned duty. The response withholds workload details.

## Represent a group explicitly

First share the actor with the group. The current human owner proposes a mandate as its manager and names one enrolled member as the trigger. For example, the following amendment scopes the existing inventory reservation to West, with at most two units under the same payer balance.

```json
{"type":"mandate","group":"group/support","manager":"user/mira","trigger":"user/ben","warehouse":"West","units":2,"ceiling":100,"expiresAt":1900000000}
```

After independent review, the named requester sends `{"change":"invokeMandate","group":"group/support","proposal":{...}}` with a complete inventory proposal. This creates a management request for review. The reviewed intent identifies both the human and the group. Membership changes remove the mandate. Personal requests never fall back to it. There is no group dispatch through the Job endpoint.

## Personal enrollment

On a new management journal without child permissions, add this coordinator field.

```json
{"governance":{"profile":"personal","owner":"user/ana","allowOwnerConfirmation":true,"transitionReviewer":"user/lee","organizationalReviewers":["user/pat"]}}
```

Use distinct owner and requester credentials for Ana. The owner must accept each of the three actors. A fresh owner session can send `confirm` on the request decisions route if explicitly enabled. The audit record labels this `owner_confirmation` with zero independent votes. Sharing and sponsorship stay disabled.

Only the owner can propose `{"type":"organizational"}`. Only the enrolled transition reviewer can inspect and approve that proposal in the reviewer role. They receive no ongoing business review rights. The named organizational reviewers become eligible after commit. Keep the original enrollment settings across restarts. Replacing them cannot switch profiles.

## Change a native catalog

Enroll an explicit local [policyConfig](README.md) first. Only the operator can propose a new catalog. Advance the catalog and all assignment revisions to the next catalog number. Keep at least one currently authorized catalog reviewer. This path cannot add catalog reviewers or change external providers.

Inspect the comparison against 228 synthetic probes and the current policy inputs rebuilt for up to 16 recent operations. Any unavailable result or observed expansion of permission blocks activation. A shadow comparison gives evidence only for the inputs tested. An independent reviewer under the active catalog must approve the exact digest. A rollback is another reviewed revision under these rules. The original bootstrap file remains pinned. The journal stores the approved replacement and the coordinator recompiles it on restart. Check the live revision and digests in `GET /v1alpha1/integrations`.
