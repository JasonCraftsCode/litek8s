//! Editable catalogs are native, explicitly enrolled mappings only. External
//! providers must still go through separate operator qualification.
use super::*;
use crate::{
    domain::governance::Installed,
    policy::{Catalog, CatalogSpec, Change, Checkpoint, Evidence, Prepared, shadow_report},
};
use std::collections::BTreeMap;

fn snapshots(s: &Site<'_>) -> Result<Vec<Value>> {
    // Compare the current inventory scope even on a drained site with no
    // proposals, then replay the most recent distinct journaled requests.
    let fixture = verify_cases(CASES)?;
    let p = crate::rehearsal::proposal(&fixture["fixture"])?;
    let mut checks =
        s.a.policy_inputs(&p, "user/ana", &BTreeSet::new(), "catalog-check");
    let mut rows =
        s.db.prepare("SELECT data FROM operations WHERE tenant=?1 ORDER BY rowid DESC LIMIT 16")?;
    for raw in rows.query_map([&s.a.tenant], |row| row.get::<_, String>(0))? {
        let o: Operation = serde_json::from_str(&raw?)?;
        let sources = serde_json::from_value(o.intent["sources"].clone())?;
        checks.extend(s.a.policy_inputs(&o.proposal, &o.subject, &sources, &o.attempt));
    }
    Ok(checks)
}
fn compare(
    s: &Site<'_>,
    runtime: &policies::Runtime,
    candidate: &CatalogSpec,
    c: &Caller,
    checkpoint: Option<&Checkpoint>,
) -> Result<(Change, Value)> {
    let prior = runtime.local_spec(&s.a)?;
    ensure!(
        !s.a.personal
            && candidate.revision
                == prior
                    .revision
                    .checked_add(1)
                    .context("revision exhausted")?
            && candidate.reviewers.is_subset(&prior.reviewers)
            && candidate.reviewers.iter().all(|user| s.a.human(user)
                && s.a.reviewers.contains(user)
                && s.a.person(user) == user),
        "unavailable catalog change"
    );
    ensure!(
        candidate
            .assignments
            .iter()
            .all(|row| row.policy_revision == candidate.revision),
        "assignment version mismatch"
    );
    let current = runtime.active(&s.a)?;
    let proposed = Catalog::compile(candidate.clone(), &BTreeMap::new())?;
    let shadow = shadow_report(prior.clone(), candidate.clone())?;
    let evidence = Evidence::default();
    let active = Prepared {
        catalog: &current,
        evidence: &evidence,
    };
    let inputs = snapshots(s)?;
    let change = match checkpoint {
        None => Change::preview(
            &active,
            proposed,
            &evidence,
            c,
            &inputs,
            s.a.revision,
            s.now,
        )?,
        Some(checkpoint) => Change::restore(&active, proposed, &inputs, s.a.revision, checkpoint)?,
    };
    // A newer number alone cannot make a rollback safe. Reject observed
    // expansions and evaluation failures, even for a formerly active bundle.
    let safe = |before: &Value, after: &Value| {
        before["decision"] == "allow" && after["decision"] != "unavailable"
            || before["decision"] == "deny" && after["decision"] == "deny"
    };
    ensure!(
        shadow["mismatches"]
            .as_array()
            .context("missing comparison")?
            .iter()
            .all(|v| safe(&v["current"], &v["candidate"]))
            && change
                .comparison()
                .iter()
                .all(|v| safe(&v["before"]["result"], &v["after"]["result"])),
        "unsafe policy change"
    );
    let mut view = impact(s, &s.a)?;
    view["policy"] = json!({"comparisonDigest":change.digest(),"recordedChecks":change.comparison().len(),"shadow":shadow});
    Ok((change, view))
}

pub(super) fn stage(
    s: &Site<'_>,
    runtime: &policies::Runtime,
    candidate: &CatalogSpec,
    proposer: &Caller,
) -> Result<(Checkpoint, Value)> {
    ensure!(
        proposer.role == "operator"
            && proposer.fresh
            && !candidate.reviewers.contains(&proposer.subject),
        "operator proposal required"
    );
    let (change, view) = compare(s, runtime, candidate, proposer, None)?;
    Ok((change.checkpoint(), view))
}

pub(super) fn activate(
    s: &mut Site<'_>,
    runtime: &policies::Runtime,
    candidate: &CatalogSpec,
    p: &Pending,
    reviewer: &Caller,
) -> Result<()> {
    ensure!(p.role == "operator", "operator proposal required");
    let checkpoint = p.catalog_review.as_ref().context("missing comparison")?;
    let (change, view) = compare(s, runtime, candidate, reviewer, Some(checkpoint))?;
    ensure!(view == p.impact, "conflict");
    let previous = runtime.active(&s.a)?;
    let pin = change.digest().to_owned();
    s.activate_policy(&previous, change, &pin, reviewer)?;
    s.a.governance.installed = Some(Installed {
        bootstrap_digest: runtime.catalog.digest().into(),
        catalog: candidate.clone(),
    });
    Ok(())
}
