//! The current authority, never the candidate, chooses the reviewer. Apply
//! revocations, audit and attempt fencing in the originating write transaction.
mod catalog;
use super::*;
use crate::domain::governance::{Amendment, Enrollment, Pending};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(
    tag = "change",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Command {
    InvokeMandate {
        group: String,
        proposal: Proposal,
    },
    Oversight {
        revision: u64,
        duty: String,
    },
    #[serde(rename = "inspectGovernance")]
    Inspect {},
    #[serde(rename = "proposeGovernance")]
    Propose {
        revision: u64,
        reason: String,
        amendment: Amendment,
    },
    #[serde(rename = "revokeGovernance")]
    Revoke {
        revision: u64,
        reason: String,
        amendment: Amendment,
    },
    #[serde(rename = "reviewGovernance")]
    Review {
        revision: u64,
        digest: String,
        decision: Decision,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Decision {
    Approve,
    Refuse,
}
pub(super) fn matches(body: &Value) -> bool {
    matches!(
        body["change"].as_str(),
        Some(
            "invokeMandate"
                | "oversight"
                | "inspectGovernance"
                | "proposeGovernance"
                | "revokeGovernance"
                | "reviewGovernance"
        )
    )
}
fn author(a: &Authority, c: &Caller) -> bool {
    c.role == "operator"
        || c.role == "owner" && a.human(&c.subject) && a.owners.get(SUPPORT) == Some(&c.subject)
}
fn transition_reviewer(a: &Authority, c: &Caller) -> bool {
    a.personal
        && c.role == "reviewer"
        && a.humans.contains(&c.subject)
        && a.person(&c.subject) == c.subject
        && matches!(&a.governance.enrollment,Some(Enrollment::Personal{transition_reviewer,..}) if transition_reviewer==&c.subject)
        && a.governance
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.amendment, Amendment::Organizational {}))
}
fn reviewer(a: &Authority, c: &Caller) -> bool {
    c.role == "reviewer"
        && a.human(&c.subject)
        && a.person(&c.subject) == c.subject
        && a.reviewers.contains(&c.subject)
}
fn check_request(s: &Site<'_>, c: &Caller, revision: u64) -> Result<()> {
    ensure!(
        !s.locked && c.tenant == s.a.tenant && c.fresh,
        "verified assurance required"
    );
    ensure!(s.a.revision_of_grants == revision, "conflict");
    Ok(())
}
fn current(s: &Site<'_>) -> bool {
    !s.a.suspended
        && !s.a.governance_due(s.now)
        && s.now < s.a.expires
        && s.a.revision >= s.a.minimum
        && [SUPPORT, STOCK, INVENTORY]
            .iter()
            .all(|id| s.a.accepted(id))
}
fn pending_review<'a>(
    s: &'a Site<'_>,
    c: &Caller,
    revision: u64,
    pin: &str,
) -> Result<&'a Pending> {
    check_request(s, c, revision)?;
    ensure!(
        current(s) && (reviewer(&s.a, c) || transition_reviewer(&s.a, c)),
        "ineligible reviewer"
    );
    let p = s.a.governance.pending.as_ref().context("conflict")?;
    let mut unsigned = p.clone();
    unsigned.digest.clear();
    ensure!(
        digest(&("governance-proposal@1", &s.a.tenant, &unsigned))? == pin,
        "conflict"
    );
    ensure!(
        p.revision == revision
            && p.digest == pin
            && p.created_at <= s.now
            && s.now < p.expires_at
            && p.basis == s.a.governance_basis(s.generation)?,
        "conflict"
    );
    ensure!(
        s.a.person(&p.author) != c.subject
            && !p.amendment.beneficiary(&c.subject, &s.a)
            && s.a.owners.get(SUPPORT) != Some(&c.subject),
        "independent review required"
    );
    Ok(p)
}
fn review_input(s: &Site<'_>, c: &Caller, p: &Pending) -> Result<Value> {
    // This site has precisely one editable action family. Bind the catalog's
    // existing reviewer check to the exact change rather than an action vote.
    let operation = crate::rehearsal::proposal(&verify_cases(CASES)?["fixture"])?;
    Ok(s.a.policy_input(
        &operation,
        &p.author,
        "mayReview",
        json!({"type":"human","id":c.subject,"rights":["mayReview"]}),
        &format!("governance/{}", p.digest),
    ))
}
fn mandate_attempt(s: &Site<'_>, c: &Caller, group: &str, proposal: &Proposal) -> Result<String> {
    proposal.validate().context("invalid_input")?;
    let attempt = format!("mandate:{group}");
    ensure!(
        current(s)
            && c.role == "requester"
            && s.a.person(&c.subject) == c.subject
            && s.a
                .mandate_manager(proposal, &c.subject, &attempt)
                .is_some(),
        "no active mandate"
    );
    Ok(attempt)
}
pub(super) fn inputs(s: &Site<'_>, c: &Caller, body: &Value) -> Result<Vec<Value>> {
    match parse(body.clone())? {
        Command::Review {
            revision, digest, ..
        } => {
            let p = pending_review(s, c, revision, &digest)?;
            Ok(vec![review_input(s, c, p)?])
        }
        Command::InvokeMandate { group, proposal } => {
            let attempt = mandate_attempt(s, c, &group, &proposal)?;
            s.policy_inputs(&proposal, &c.subject, &attempt, &[])
        }
        _ => Ok(vec![]),
    }
}
fn callers(a: &Authority) -> BTreeSet<&String> {
    a.humans.iter().filter(|h| a.can_invoke(h)).collect()
}
fn impact(s: &Site<'_>, next: &Authority) -> Result<Value> {
    let before = callers(&s.a);
    let after = callers(next);
    let children:Vec<String>=s.db.prepare("SELECT id FROM child_instances WHERE tenant=?1 AND root=?2 AND retired=0 AND expires>?3 ORDER BY id")?
        .query_map(params![s.a.tenant,SUPPORT,s.now],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let pending:i64=s.db.query_row("SELECT count(*) FROM operations WHERE tenant=?1 AND state IN ('pending','approved','reserved')",[&s.a.tenant],|r|r.get(0))?;
    let issued:i64=s.db.query_row("SELECT count(*) FROM operations WHERE tenant=?1 AND state IN ('unknown','billing_pending')",[&s.a.tenant],|r|r.get(0))?;
    Ok(
        json!({"callersAdded":after.difference(&before).collect::<Vec<_>>(),
        "callersRemoved":before.difference(&after).collect::<Vec<_>>(),
        "remainingCallers":after,"reviewersAdded":next.reviewers.difference(&s.a.reviewers).collect::<Vec<_>>(),
        "reviewersRemoved":s.a.reviewers.difference(&next.reviewers).collect::<Vec<_>>(),
        "affectedDescendants":children,"pendingWork":pending,"inFlight":issued,
        "dataDestinations":[INVENTORY],"budgetMicros":next.budget,"ceilingMicros":next.ceiling,
        "units":next.units,"actor":SUPPORT,"historyShared":false,"credentialsShared":false,
        "governance":if next.personal{"personal"}else{"organizational"},
        "executionRightsChanged":s.a.rights!=next.rights}),
    )
}

fn invalidate(s: &mut Site<'_>) -> Result<Vec<Value>> {
    s.a.revision_of_grants =
        s.a.revision_of_grants
            .checked_add(1)
            .context("grant revision exhausted")?;
    s.a.governance.pending = None;
    // Child settlement remains available against durable balances after
    // authority is withdrawn. Never release compute or money on revocation.
    s.db.execute(
        "UPDATE child_instances SET retired=1 WHERE tenant=?1 AND root=?2 AND retired=0",
        params![s.a.tenant, SUPPORT],
    )?;
    succession::fence(s)
}

pub(super) fn sweep(s: &mut Site<'_>) -> Result<()> {
    if s.locked {
        return Ok(());
    }
    if let Some(p) = &s.a.governance.pending
        && (s.now >= p.expires_at || p.basis != s.a.governance_basis(s.generation)?)
    {
        let expired = s.a.governance.pending.take().context("missing proposal")?;
        s.event(
            "governanceExpired",
            json!({"digest":expired.digest,"author":expired.author}),
        )?;
    }
    let expired = s.a.expire_governance(s.now)?;
    if !expired.is_empty() {
        let cleanup = invalidate(s)?;
        s.event(
            "grantsExpired",
            json!({"grants":expired,"revision":s.a.revision_of_grants,"stopping":cleanup.len()}),
        )?;
    }
    Ok(())
}

fn propose(
    runtime: Option<&policies::Runtime>,
    s: &mut Site<'_>,
    c: &Caller,
    revision: u64,
    reason: String,
    amendment: Amendment,
    revoke: bool,
) -> Result<Reply> {
    check_request(s, c, revision)?;
    ensure!(
        author(&s.a, c)
            && !reason.trim().is_empty()
            && reason.len() <= 512
            && !reason.contains(char::is_control),
        "invalid governance request"
    );
    ensure!(
        if revoke {
            amendment.revocation()
        } else {
            current(s)
        },
        "invalid change"
    );
    if matches!(amendment, Amendment::Organizational {}) {
        ensure!(
            c.role == "owner" && s.a.personal,
            "owner authorization required"
        );
    }
    if let Amendment::Mandate { manager, .. } = &amendment {
        ensure!(
            c.role == "owner" && &c.subject == manager,
            "manager consent required"
        );
    }
    let mut next = s.a.clone();
    let (catalog_review, impact) = if let Amendment::Catalog { catalog } = &amendment {
        let (checkpoint, preview) = catalog::stage(
            s,
            runtime.context("local policyConfig required")?,
            catalog,
            c,
        )?;
        (Some(checkpoint), preview)
    } else {
        amendment.apply(&mut next, "preview", s.now)?;
        (None, impact(s, &next)?)
    };
    if revoke {
        s.a = next;
        let cleanup = invalidate(s)?;
        s.event(
            "governanceRevoked",
            json!({"subject":c.subject,"reason":reason,"amendment":amendment,"before":revision,
            "revision":s.a.revision_of_grants,"impact":impact,"stopping":cleanup.len()}),
        )?;
        return Ok((
            200,
            json!({"status":"revoked","revision":s.a.revision_of_grants,"impact":impact,"cleanup":cleanup}),
        ));
    }
    let basis = s.a.governance_basis(s.generation)?;
    if let Some(existing) = &s.a.governance.pending {
        ensure!(
            existing.author == c.subject
                && existing.role == c.role
                && existing.basis == basis
                && existing.reason == reason
                && digest(&existing.amendment)? == digest(&amendment)?,
            "conflict"
        );
        return Ok((202, json!(existing)));
    }
    let mut p = Pending {
        author: c.subject.clone(),
        role: c.role.clone(),
        basis,
        revision,
        reason,
        amendment,
        impact,
        catalog_review,
        created_at: s.now,
        expires_at: s.now.checked_add(300).context("invalid deadline")?,
        digest: String::new(),
    };
    p.digest = digest(&("governance-proposal@1", &s.a.tenant, &p))?;
    s.event("governanceProposed", json!(p))?;
    let reply = json!(p);
    s.a.governance.pending = Some(p);
    Ok((202, reply))
}
fn review(
    runtime: Option<&policies::Runtime>,
    s: &mut Site<'_>,
    c: &Caller,
    revision: u64,
    pin: &str,
    decision: Decision,
) -> Result<Reply> {
    let p = pending_review(s, c, revision, pin)?.clone();
    let check = s.a.check_record(&review_input(s, c, &p)?, s.now);
    ensure!(
        check["result"]["decision"] == "allow",
        "review denied by active policy"
    );
    if matches!(decision, Decision::Refuse) {
        s.a.governance.pending = None;
        s.event(
            "governanceRefused",
            json!({"digest":pin,"reviewer":c.subject,"check":check}),
        )?;
        return Ok((200, json!({"status":"refused","revision":revision})));
    }
    if let Amendment::Catalog { catalog } = &p.amendment {
        catalog::activate(
            s,
            runtime.context("local policyConfig required")?,
            catalog,
            &p,
            c,
        )?;
    } else {
        let mut next = s.a.clone();
        p.amendment.apply(&mut next, &c.subject, s.now)?;
        ensure!(impact(s, &next)? == p.impact, "conflict");
        s.a = next;
    }
    let cleanup = invalidate(s)?;
    s.event("governanceActivated",json!({"digest":pin,"reviewer":c.subject,"author":p.author,"reason":p.reason,
        "check":check,"before":revision,"revision":s.a.revision_of_grants,"stopping":cleanup.len()}))?;
    Ok((
        200,
        json!({"status":"activated","revision":s.a.revision_of_grants,"cleanup":cleanup}),
    ))
}

pub(super) fn apply(
    runtime: Option<&policies::Runtime>,
    s: &mut Site<'_>,
    c: &Caller,
    body: Value,
) -> Result<Reply> {
    let command: Command = parse(body)?;
    match command {
        Command::InvokeMandate { group, proposal } => {
            let attempt = mandate_attempt(s, c, &group, &proposal)?;
            let op = s.propose(&id()?, &c.subject, proposal, &attempt)?;
            Ok(result(&op, true))
        }
        Command::Oversight { revision, duty } => {
            check_request(s, c, revision)?;
            ensure!(
                c.role == "requester"
                    && s.a.human(&c.subject)
                    && s.a.person(&c.subject) == c.subject
                    && s.a.graph.oversight(SUPPORT, &c.subject, &duty),
                "no oversight grant"
            );
            match duty.as_str() {
                "pause" => s.a.suspended = true,
                "revoke" => s.a.withdraw_execution(),
                _ => anyhow::bail!("invalid duty"),
            }
            let cleanup = invalidate(s)?;
            s.event(
                "supervisorIntervened",
                json!({"subject":c.subject,"duty":duty,"before":revision,
                "revision":s.a.revision_of_grants,"stopping":cleanup.len()}),
            )?;
            // An oversight-only principal receives no workload identifiers.
            Ok((
                200,
                json!({"status":"fenced","revision":s.a.revision_of_grants}),
            ))
        }
        Command::Inspect {} => {
            if transition_reviewer(&s.a, c) && c.fresh {
                return Ok((
                    200,
                    json!({"revision":s.a.revision_of_grants,"pending":s.a.governance.pending}),
                ));
            }
            ensure!(author(&s.a, c) || reviewer(&s.a, c), "not authorized");
            Ok((
                200,
                json!({"revision":s.a.revision_of_grants,"pending":s.a.governance.pending,
                "standing":s.a.governance.standing,"parents":s.a.graph.parents[SUPPORT],"shared":s.a.shared,
                "reviewers":s.a.reviewers,"personal":s.a.personal}),
            ))
        }
        Command::Propose {
            revision,
            reason,
            amendment,
        } => propose(runtime, s, c, revision, reason, amendment, false),
        Command::Revoke {
            revision,
            reason,
            amendment,
        } => propose(runtime, s, c, revision, reason, amendment, true),
        Command::Review {
            revision,
            digest,
            decision,
        } => review(runtime, s, c, revision, &digest, decision),
    }
}

#[cfg(test)]
mod tests;
