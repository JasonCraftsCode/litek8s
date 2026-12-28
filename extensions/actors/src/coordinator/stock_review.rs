//! One additional review step for the built-in non-sensitive West counter.
//! This produces neither a Vote nor an effect claim. An independent service
//! signs the exact reviewed launch and one input. Every guard is checked
//! again while the same transaction records the source read.
use super::*;
use crate::runner::Assignment;
use ed25519_dalek::{Signature, VerifyingKey};
use std::io::Read;

const SERVICE: &str = "service/stock-review";
const RULE: &str = "west-stock-totals@1";
const DOMAIN: &str = "litek8s-actors/stock-review/v1";
const FIELDS: [&str; 5] = ["order", "revision", "sku", "warehouse", "available"];
const LIFETIME: i64 = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    reviewer: String,
    pub(super) owner: String,
    #[serde(deserialize_with = "succession::verification_key")]
    public_key: Option<VerifyingKey>,
    decisions_file: PathBuf,
}

impl Settings {
    pub(super) fn validate_stock_review(&mut self, base: &Path) -> Result<()> {
        let Some(config) = &self.stock_review else {
            return Ok(());
        };
        let authority = self.initial_authority()?;
        let key = config
            .public_key
            .context("independent stock reviewer required")?;
        ensure!(
            self.profile == "trusted-http"
                && self.tenant == "shop-8"
                && self
                    .oversight
                    .as_ref()
                    .is_some_and(|o| o.registers("service/watch"))
                && config.reviewer == SERVICE
                && authority.human(&config.owner)
                && authority.person(&config.owner) == config.owner
                && authority.directory_role(&config.owner, "owner")
                && ![self.audit_key, self.retirement_key, self.departure_key].contains(&Some(key))
                && !config.decisions_file.as_os_str().is_empty(),
            "invalid stock review enrollment"
        );
        let path = base.join(&config.decisions_file);
        ensure!(
            self.evidence
                .as_ref()
                .context("missing verifier feed")?
                .canonicalize()?
                != path.canonicalize()?,
            "stock decisions must use a separate file"
        );
        let config = self.stock_review.as_mut().context("missing stock review")?;
        config.decisions_file = path;
        config.decisions()?;
        Ok(())
    }
}

impl Config {
    pub(super) fn report(&self) -> Value {
        json!({"reviewer":self.reviewer,"owner":self.owner,"rule":RULE,"action":"inventory.lookup@1",
            "fields":FIELDS,"warehouse":"West","maximumReads":1,"maximumMicros":0,"maxAgeSeconds":LIFETIME,
            "humanLaunchRequired":true,"key":self.public_key.map(|key|hex::encode(key.as_bytes()))})
    }

    fn decisions(&self) -> Result<Value> {
        ensure!(
            self.decisions_file.metadata()?.is_file(),
            "regular decision file required"
        );
        let mut bytes = Vec::new();
        std::fs::File::open(&self.decisions_file)?
            .take(131_073)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 131_072, "oversized stock review file");
        Ok(api::parse_object(&bytes)?)
    }

    /// This is a closed trial action. A different site, order, purpose or
    /// field projection requires separate eligibility and release testing.
    pub(super) fn eligible(&self, proposal: &Proposal) -> bool {
        proposal.action == "inventory.lookup@1"
            && proposal.target.warehouse == "West"
            && proposal.target.order == "R-17"
            && proposal.target.revision == 6
            && proposal.arguments.sku == "SKU-42"
            && proposal.arguments.quantity == 1
            && proposal.purpose.id == "fulfil-R-17"
            && proposal.purpose.revision == 1
    }

    fn independent(&self, s: &Site<'_>, launch: &Operation) -> bool {
        self.reviewer == SERVICE
            && s.a.tenant == "shop-8"
            && !s.a.personal
            && s.a.independent
            && s.a.accepted(STOCK)
            && s.a.owners.get(STOCK) == Some(&self.owner)
            && s.a.person(&self.owner) == self.owner
            && s.a.owners.get(SUPPORT) != Some(&self.owner)
            && launch.subject != self.owner
            && !launch
                .reviews()
                .any(|v| v.confirmation || v.human == self.owner)
            && launch.status == "approved"
            && launch.exception.is_none()
            && !launch.cancelled
            && launch.generation == s.generation
            && !s.locked
            && !s.a.suspended
            && !s.a.governance_due(s.now)
            && s.a.can_invoke(&launch.subject)
            && launch.valid_review(&s.a, s.now)
    }

    fn expected(
        &self,
        s: &Site<'_>,
        a: &Assignment,
        launch: &Operation,
        op: &Operation,
        health: &str,
    ) -> Result<Value> {
        Ok(
            json!({"decision":"approve","rule":RULE,"reviewer":SERVICE,"owner":self.owner,"tenant":s.a.tenant,
            "actor":SUPPORT,"initiator":launch.subject,"runId":launch.id,"requestRevision":launch.revision,
            "requestDigest":launch.digest,"request":op.proposal,"destination":INVENTORY,"fields":FIELDS,
            "maximumReads":1,"maximumMicros":0,"policyRevision":s.a.revision,
            "authorityDigest":digest(&s.a.basis(op.proposal.mode()))?,"generation":s.generation,
            "attempt":a.attempt,"attemptGeneration":a.generation,"podUid":a.pod_uid,"grantRevision":a.grant_revision,
            "healthEvidence":health}),
        )
    }

    fn verify(
        &self,
        s: &Site<'_>,
        a: &Assignment,
        launch: &Operation,
        op: &Operation,
    ) -> Result<Value> {
        ensure!(
            self.eligible(&op.proposal)
                && self.independent(s, launch)
                && launch.intent["stockReview"] == self.report()
                && digest(&launch.intent)? == launch.digest
                && launch.intent["approvedInput"] == json!(op.proposal)
                && launch.intent["run"]["run"] == a.run
                && launch.intent["run"]["generation"] == a.generation
                && launch.intent["run"]["placement"] == json!(a.placement)
                && a.run == launch.id
                && a.tenant == s.a.tenant
                && launch.attempt == a.attempt
                && a.attempt == op.attempt
                && op.subject == launch.subject
                && op.status == "pending"
                && op.revision == 1
                && op.vote.is_none()
                && op.exception.is_none()
                && !op.quarantined
                && op.intent.get("run").is_none()
                && op.intent["proposal"] == json!(op.proposal)
                && op.intent["destination"] == INVENTORY
                && op.intent["authority"] == s.a.basis(op.proposal.mode())
                && digest(&op.intent)? == op.digest,
            "ineligible machine step"
        );
        ensure!(
            Queue::ready(s.db, &a.tenant, &a.attempt, s.now)? == *a
                && !s.oversight_held(&a.attempt)?
                && s.coverage(&a.attempt)?,
            "unavailable workload evidence"
        );
        // An adverse observation, finding or earlier use permanently excludes
        // this attempt from automatic approval. Quiet time cannot clear it.
        let blocked:bool=s.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM audit WHERE tenant=?1
             AND json_extract(payload,'$.evidence.attempt')=?2 AND
             (json_extract(payload,'$.kind') IN ('stockRead','stockReview') OR
              (json_extract(payload,'$.kind')='oversight' AND
               (json_extract(payload,'$.evidence.action') IN ('finding','advisory','held') OR
                json_extract(payload,'$.evidence.marker') IN ('restrictedLead','resourceSpike','transferBlocked')))))",
            params![a.tenant,a.attempt],|r|r.get(0))?;
        ensure!(!blocked, "prior incident or read");
        let watcher =
            s.a.oversight_for("service/watch", s.generation, s.now)
                .filter(|g| {
                    g.sources.contains("monitoring")
                        && g.sources.contains("denials")
                        && g.run.as_ref().is_none_or(|id| id == &a.run)
                })
                .context("monitoring assignment unavailable")?;
        let raw:String=s.db.query_row(
            "SELECT payload FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
             AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='observation'
             AND json_extract(payload,'$.evidence.assignment')=?3 AND json_extract(payload,'$.evidence.revision')=?4
             AND position>coalesce((SELECT max(position) FROM audit WHERE tenant=?1
               AND json_extract(payload,'$.kind')='oversight' AND json_extract(payload,'$.evidence.attempt')=?2
               AND json_extract(payload,'$.evidence.action')='resynchronized'),0)
             AND json_extract(payload,'$.evidence.source')='monitoring' ORDER BY position DESC LIMIT 1",
            params![a.tenant,a.attempt,watcher.id,i64::try_from(watcher.revision)?],|r|r.get(0))?;
        let signal: Value = serde_json::from_str(&raw)?;
        let e = &signal["evidence"];
        let health = e["eventId"].as_str().context("missing health evidence")?;
        let observed = e["occurredAt"].as_i64().context("missing health time")?;
        ensure!(
            e["by"] == "service/verifier"
                && e["marker"] == "workerHealthy"
                && e["actor"] == SUPPORT
                && e["run"] == a.run
                && e["generation"] == a.generation
                && e["podUid"] == json!(a.pod_uid)
                && e["grantRevision"] == json!(a.grant_revision)
                && (s.now.saturating_sub(LIFETIME)..=s.now).contains(&observed),
            "invalid health observation"
        );
        let decisions = self.decisions()?;
        let envelope = &decisions[&a.attempt];
        ensure!(
            envelope.as_object().is_some_and(|v| v.len() == 2),
            "missing signed stock decision"
        );
        let proof = &envelope["statement"];
        let issued = proof["issuedAt"]
            .as_i64()
            .context("missing decision time")?;
        let expires = proof["expiresAt"].as_i64().context("missing expiration")?;
        ensure!(
            observed <= issued
                && issued <= s.now
                && s.now < expires
                && expires <= issued.saturating_add(LIFETIME)
                && expires <= launch.expiry
                && expires <= a.deadline
                && expires <= watcher.expires_at,
            "expired stock decision"
        );
        let mut expected = self.expected(s, a, launch, op, health)?;
        expected["issuedAt"] = json!(issued);
        expected["expiresAt"] = json!(expires);
        ensure!(*proof == expected, "changed review scope");
        let signature = hex::decode(
            envelope["signature"]
                .as_str()
                .context("missing review signature")?,
        )?;
        self.public_key.context("no reviewer")?.verify_strict(
            &serde_jcs::to_vec(&(DOMAIN, proof))?,
            &Signature::from_slice(&signature)?,
        )?;
        Ok(
            json!({"statementDigest":digest(proof)?,"healthEvidence":health,"issuedAt":issued,"expiresAt":expires,
            "reviewer":SERVICE,"owner":self.owner,"fields":FIELDS,"purpose":op.proposal.purpose,
            "target":op.proposal.target,"maximumReads":1,"maximumMicros":0,"generation":s.generation,
            "attemptGeneration":a.generation,"podUid":a.pod_uid,"grantRevision":a.grant_revision}),
        )
    }

    pub(super) fn authorize(
        &self,
        s: &Site<'_>,
        a: &Assignment,
        launch: &Operation,
        op: &Operation,
    ) -> Result<bool> {
        let verdict = self.verify(s, a, launch, op);
        let allowed = verdict.is_ok();
        let proof = verdict.unwrap_or(Value::Null);
        s.event(if allowed{"stockReview"}else{"stockReviewRefused"},
            json!({"rule":RULE,"reviewer":SERVICE,"attempt":op.attempt,"run":launch.id,
                "requestRevision":launch.revision,"requestDigest":launch.digest,
                "operation":op.id,"revision":op.revision,"digest":op.digest,"proof":proof,
                "reasonCode":if allowed{"exact_stock_read"}else{"stock_review_unverified"},
                "explanation":if allowed{"The independent reviewer authorized one exact West stock total under a current human-approved launch."}
                    else{"No eligible, current and independently signed stock decision was established."}}))?;
        Ok(allowed)
    }
}

#[cfg(test)]
mod tests;
