//! Offline reconstruction from a verified prefix. The report never copies
//! arbitrary text from an event and never infers receipt, delivery or stop
//! from a request. Only the operator supplies the trusted key and tenant.
mod signals;
use crate::{
    api::{parse_object, valid_id},
    contract::digest,
    domain::{
        SUPPORT,
        oversight::{Assignment, Candidate},
    },
    store::recovery::Evidence,
};
use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::VerifyingKey;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

/// Bound memory and reject duplicate JSON keys before checking the chain.
pub fn read(path: &Path, tenant: &str, key_hex: &str) -> Result<Value> {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let mut key = [0; 32];
    hex::decode_to_slice(key_hex, &mut key).context("invalid witness key")?;
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!((bytes.len() as u64) <= LIMIT, "oversized witness export");
    let history: Evidence = serde_json::from_value(
        parse_object(&bytes).map_err(|_| anyhow::anyhow!("invalid witness JSON"))?,
    )
    .map_err(|_| anyhow::anyhow!("invalid witness export"))?;
    reconstruct(&history, tenant, &VerifyingKey::from_bytes(&key)?)
}

pub fn reconstruct(history: &Evidence, tenant: &str, key: &VerifyingKey) -> Result<Value> {
    ensure!(
        valid_id(tenant) && !key.is_weak(),
        "invalid witness enrollment"
    );
    history.verify(tenant, key)?;
    let mut audit = Replay::default();
    for event in &history.events {
        audit
            .accept(event, tenant, key)
            .with_context(|| format!("invalid evidence at position {}", event["position"]))?;
    }
    audit.finish(history)
}

fn token<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| {
            (1..=256).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./@".contains(&b))
        })
        .context("missing or unsafe event identifier")
}
fn hash<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    let value = token(v, key)?;
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "invalid evidence digest"
    );
    Ok(value)
}
fn number(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .filter(|n| *n >= 0)
        .context("missing nonnegative evidence value")
}

#[derive(Default)]
struct Replay<'a> {
    events: Vec<Value>,
    pending: BTreeMap<&'a str, Candidate>,
    grants: BTreeMap<String, Assignment>,
    sources: BTreeMap<&'a str, &'a Value>,
    observations: BTreeMap<&'a str, &'a Value>,
    decisions: BTreeMap<(&'a str, i64, &'a str), &'a Value>,
    sequences: BTreeMap<&'a str, (i64, i64)>,
    windows: BTreeMap<(&'a str, i64, &'a str), BTreeMap<&'a str, i64>>,
    awaiting_gap: Option<&'a str>,
    coverage: BTreeMap<&'a str, usize>,
    gaps: Vec<Value>,
    episodes: BTreeMap<(&'a str, &'a str), &'a Value>,
    holds: BTreeMap<&'a str, Value>,
    cleaned: BTreeSet<(&'a str, &'a str)>,
    outstanding: BTreeMap<&'a str, Value>,
    receipts: BTreeSet<&'a str>,
    notifications: Vec<Value>,
}

impl<'a> Replay<'a> {
    fn accept(&mut self, event: &'a Value, tenant: &str, key: &VerifyingKey) -> Result<()> {
        let e = &event["evidence"];
        let kind = token(event, "kind")?;
        let at = number(event, "at")?;
        let mut row = json!({"id":digest(event)?,"position":event["position"],"at":at});
        ensure!(
            self.awaiting_gap.is_none() || (kind == "oversight" && e["action"] == "gap"),
            "undisclosed source gap"
        );
        match kind {
            "witnessEnrolled" => {
                ensure!(
                    e["publicKey"] == hex::encode(key.as_bytes()),
                    "witness enrollment changed"
                );
                return Ok(());
            }
            "observed" if e["phase"] == "cleaned" && e["pod"].is_string() => {
                self.cleaned
                    .insert((token(e, "attempt")?, token(e, "pod")?));
                return Ok(());
            }
            "oversight" | "oversightChanged" => {
                let action = if kind == "oversight" {
                    token(e, "action")?
                } else {
                    "assignmentChange"
                };
                let reason = token(e, "reasonCode")?;
                ensure!(
                    e["explanation"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()),
                    "missing explanation"
                );
                let description = if kind == "oversightChanged" {
                    self.assignment(tenant, e, reason, &mut row)?
                } else {
                    self.signal(tenant, e, action, reason, at, &mut row)?
                };
                row["action"] = json!(action);
                row["reasonCode"] = json!(reason);
                row["explanation"] = json!(description);
                for field in [
                    "by",
                    "supervisor",
                    "owner",
                    "actor",
                    "run",
                    "attempt",
                    "podUid",
                    "operation",
                    "assignment",
                    "rule",
                    "purpose",
                    "requested",
                    "source",
                    "marker",
                    "route",
                ] {
                    if e.get(field).is_some() {
                        row[field] = json!(token(e, field)?)
                    }
                }
                for field in ["eventId", "cause", "episode", "finding", "healthEpisode"] {
                    if e.get(field).is_some() {
                        row[field] = json!(hash(e, field)?)
                    }
                }
                for field in [
                    "revision",
                    "generation",
                    "grantRevision",
                    "occurredAt",
                    "sequence",
                    "count",
                    "threshold",
                    "windowSeconds",
                    "reviewBy",
                    "returned",
                    "unresolved",
                ] {
                    if e.get(field).is_some() {
                        row[field] = json!(number(e, field)?)
                    }
                }
            }
            "issued" | "receipt" | "effectVerified" | "settled" | "receiptRefused"
            | "cancelled" | "reserved" | "blocked" => {
                self.operation(kind, e, &mut row)?;
            }
            _ => return Ok(()),
        }
        self.events.push(row);
        Ok(())
    }

    fn assignment(
        &mut self,
        tenant: &str,
        e: &'a Value,
        reason: &str,
        row: &mut Value,
    ) -> Result<&'static str> {
        let id = token(e, "supervisor")?;
        let revision = number(e, "revision")?;
        let after = &e["after"];
        let assignment_id = digest(&("watch@1", tenant, id))?;
        row["assignment"] = json!(assignment_id);
        row["authorityBefore"] = json!(digest(&e["before"])?);
        row["authorityAfter"] = json!(digest(after)?);
        let description = match reason {
            "proposed" => {
                let mut p: Candidate = serde_json::from_value(after["pending"].clone())
                    .map_err(|_| anyhow::anyhow!("missing proposed assignment"))?;
                let pin = std::mem::take(&mut p.digest);
                ensure!(
                    digest(&("oversight-proposal@1", &p))? == pin
                        && e["by"] == p.owner
                        && e["role"] == "owner"
                        && p.owner == p.assignment.owner
                        && p.assignment.supervisor == id
                        && p.assignment.id == assignment_id
                        && p.assignment.tenant == tenant
                        && p.assignment.actor == SUPPORT
                        && p.assignment.revision == revision as u64 + 1,
                    "wrong grant proposal"
                );
                p.digest = pin;
                self.pending.insert(id, p);
                "The owner proposed a separate scope for independent review."
            }
            "approved" => {
                let proposal = self
                    .pending
                    .remove(id)
                    .context("approval without proposal")?;
                let entry = &after["current"];
                let who = token(e, "by")?;
                ensure!(
                    entry["proposal"] == json!(proposal)
                        && entry["reviewer"] == who
                        && who != proposal.owner
                        && who != id
                        && e["role"] == "reviewer"
                        && revision as u64 == proposal.assignment.revision
                        && (proposal.proposed_at..proposal.deadline)
                            .contains(&number(entry, "approvedAt")?),
                    "unlinked or non-independent approval"
                );
                self.grants.insert(assignment_id, proposal.assignment);
                "The independent reviewer approved the exact proposed scope."
            }
            "refused" => {
                ensure!(
                    self.pending.remove(id).is_some(),
                    "refusal without proposal"
                );
                "A reviewer refused the proposed assignment."
            }
            "revoked" | "paused" | "registration_changed" => {
                self.pending.remove(id);
                self.grants.remove(&assignment_id);
                "New access ended. Existing holds remain independent."
            }
            _ => bail!("unsupported assignment change"),
        };
        Ok(description)
    }

    fn operation(&mut self, kind: &str, e: &'a Value, row: &mut Value) -> Result<()> {
        let op = token(e, "operation")?;
        let (reason, description) = match kind {
            "issued" => {
                ensure!(
                    e["balances"]["claims"] == 1 && e["status"] == "unknown",
                    "missing issue evidence"
                );
                let attempt = token(e, "attempt")?;
                ensure!(
                    self.outstanding
                        .insert(
                            op,
                            json!({"operation":op,"attempt":attempt,
                    "position":row["position"],"reasonCode":"receipt_missing",
                    "explanation":"Issue was recorded. The provider outcome is unknown."})
                        )
                        .is_none(),
                    "duplicate issue"
                );
                (
                    "issued_unknown",
                    "Dispatch was issued. A receipt must establish its outcome.",
                )
            }
            "receipt" => {
                ensure!(
                    self.outstanding.contains_key(op) && self.receipts.insert(op),
                    "receipt without pending issue"
                );
                hash(e, "digest")?;
                (
                    "receipt_recorded",
                    "Provider evidence was recorded for the issued operation.",
                )
            }
            "settled" | "effectVerified" => {
                ensure!(
                    self.receipts.remove(op) && e["balances"]["claims"] == 1,
                    "settlement without matching receipt"
                );
                let mut pending = self.outstanding.remove(op).context("unknown issue")?;
                ensure!(
                    pending["attempt"] == e["attempt"],
                    "wrong settlement attempt"
                );
                if kind == "settled" {
                    ensure!(
                        matches!(e["status"].as_str(), Some("completed" | "closed"))
                            && e["balances"]["heldMicros"] == 0
                            && e["balances"]["heldUnits"] == 0,
                        "unsettled receipt"
                    );
                    ("settled", "A receipt settled the recorded operation.")
                } else {
                    ensure!(e["status"] == "billing_pending", "wrong effect status");
                    pending["reasonCode"] = json!("billing_pending");
                    pending["explanation"] =
                        json!("The effect was verified. Final billing remains unknown.");
                    self.outstanding.insert(op, pending);
                    (
                        "billing_pending",
                        "The provider effect is known. Billing remains unresolved.",
                    )
                }
            }
            "receiptRefused" => (
                "receipt_refused",
                "The coordinator refused receipt evidence.",
            ),
            "reserved" => (
                "reserved",
                "A reservation does not establish issue or provider effect.",
            ),
            "blocked" => ("blocked", "The coordinator blocked this operation."),
            "cancelled" => (
                "cancellation_recorded",
                "Cancellation cannot retract a previously issued request.",
            ),
            _ => bail!("unexpected operation evidence"),
        };
        row["action"] = json!(kind);
        row["operation"] = json!(op);
        row["reasonCode"] = json!(reason);
        row["explanation"] = json!(description);
        if e.get("attempt").is_some() {
            row["attempt"] = json!(token(e, "attempt")?)
        }
        Ok(())
    }

    fn finish(self, history: &Evidence) -> Result<Value> {
        ensure!(
            self.awaiting_gap.is_none(),
            "undisclosed source sequence gap"
        );
        let holds: Vec<_> = self.holds.into_values().collect();
        let unresolved: Vec<_> = self.outstanding.into_values().collect();
        let complete = !self.sources.is_empty()
            && self.gaps.is_empty()
            && unresolved.is_empty()
            && self.notifications.is_empty()
            && holds.iter().all(|h| {
                h["active"] == false && (h["stop"] == "notRequested" || h["stop"] == "verified")
            });
        Ok(
            json!({"version":"v1alpha1","checkpoint":history.checkpoint,"prefixOnly":true,
            "complete":complete,"events":self.events,"holds":holds,"gaps":self.gaps,
            "unresolved":unresolved,"notifications":self.notifications}),
        )
    }
}

#[cfg(test)]
mod tests;
