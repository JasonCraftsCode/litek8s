use super::*;
use ed25519_dalek::{Signature, VerifyingKey};

/// The public key is supplied by trusted site configuration. No signature
/// or acknowledgement alone is a send right.
pub enum Gate<'a> {
    Immediate,
    Reserve(&'a VerifyingKey),
    Acknowledge(&'a VerifyingKey, &'a Signature),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt {
    tenant: String,
    provider_account: String,
    operation_id: String,
    digest: String,
    receipt_id: String,
    quantity: u64,
    micros: Option<u64>,
    closed: bool,
}

impl Site<'_> {
    pub fn balance(&self, id: &str) -> Result<Value> {
        let row = self
            .db
            .query_row(
                "SELECT held,spent,units,settled,issued FROM balances WHERE tenant=?1 AND op=?2",
                params![self.a.tenant, id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?
            .unwrap_or_default();
        Ok(
            json!({"heldMicros":row.0,"spentMicros":row.1,"heldUnits":row.2,"settledUnits":row.3,"claims":row.4}),
        )
    }
    fn release(&self, o: &mut Operation) -> Result<()> {
        if o.witness.take().is_some() {
            self.db.execute(
                "DELETE FROM balances WHERE tenant=?1 AND op=?2 AND issued=0",
                params![self.a.tenant, o.id],
            )?;
        }
        Ok(())
    }
    pub fn cancel(&self, o: &mut Operation) -> Result<()> {
        o.cancelled = true;
        if self.balance(&o.id)?["claims"] == 0 {
            self.release(o)?;
            o.status = "cancelled".into();
            o.vote = None;
            o.prior_reviews.clear();
        }
        o.revision += 1;
        self.save(o, "cancelled")
    }
    fn aggregate(&self, p: &Proposal) -> Result<(u64, u64)> {
        let a = &self.a;
        let units: i64 = self.db.query_row(
            "SELECT coalesce(sum(units+settled),0) FROM balances WHERE tenant=?1 AND order_id=?2 AND sku=?3",
            params![a.tenant,p.target.order,p.arguments.sku],|r|r.get(0))?;
        let money: i64 = self.db.query_row(
            "SELECT coalesce(sum(held+spent),0) FROM balances WHERE tenant=?1 AND payer=?2",
            params![a.tenant, a.payer],
            |r| r.get(0),
        )?;
        Ok((u64::try_from(units)?, u64::try_from(money)?))
    }
    /// Current totals include unsettled operations across attempts and
    /// transports. Only the transaction at issue can reserve the remainder.
    pub fn consequences(&self, o: &Operation) -> Result<Value> {
        let (units, money) = self.aggregate(&o.proposal)?;
        let mut view = o.preview();
        let (unit_limit, budget_limit) = self.a.limits(&o.attempt);
        view["balances"] = self.balance(&o.id)?;
        view["cumulative"] = json!({"committedOrHeldUnits":units, "unitLimit":unit_limit,
            "spentOrHeldMicros":money,"budgetMicros":budget_limit});
        let mut stmt = self.db.prepare("SELECT id,evidence FROM receipts WHERE tenant=?1 AND account=?2 AND op=?3 ORDER BY rowid LIMIT 32")?;
        let receipts = stmt.query_map(params![self.a.tenant,o.intent["account"].as_str(),o.id], |row| {
            Ok(json!({"receiptId":row.get::<_, String>(0)?, "digest":row.get::<_, String>(1)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        view["receipts"] = json!(receipts);
        view["quarantined"] = json!(o.quarantined);
        Ok(view)
    }
    fn reserve(&self, o: &Operation) -> Result<Option<&'static str>> {
        let a = &self.a;
        let p = &o.proposal;
        let (units, money) = self.aggregate(p)?;
        let (unit_limit, budget_limit) = a.limits(&o.attempt);
        if units
            .checked_add(p.arguments.quantity)
            .is_none_or(|n| n > unit_limit)
        {
            return Ok(Some("limit_exceeded"));
        }
        if money
            .checked_add(a.ceiling)
            .is_none_or(|n| n > budget_limit)
        {
            return Ok(Some("budget_exceeded"));
        }
        self.db.execute(
            "INSERT INTO balances VALUES(?1,?2,?3,?4,?5,?6,0,?7,0,0)",
            params![
                a.tenant,
                o.id,
                a.payer,
                p.target.order,
                p.arguments.sku,
                i64::try_from(a.ceiling)?,
                i64::try_from(p.arguments.quantity)?
            ],
        )?;
        Ok(None)
    }
    fn block(&self, o: &mut Operation, status: &str) -> Result<bool> {
        self.release(o)?;
        // Preserve the review revision in evidence. Once the live recheck
        // fails, restoring a grant cannot resurrect this approval or ack.
        if let Some(vote) = &mut o.vote
            && vote.expires > self.now
        {
            vote.expires = self.now;
            o.revision += 1;
        }
        o.status = status.into();
        self.save(o, "blocked")?;
        Ok(false)
    }
    /// The caller must await the enclosing Journal::write commit before
    /// using a true result. A database error, missing reply or duplicate
    /// never permits a send. Even the winner records unknown until proof.
    pub fn claim(
        &self,
        o: &mut Operation,
        p: &Proposal,
        attempt: &str,
        gate: Gate,
    ) -> Result<bool> {
        let a = &self.a;
        if self.balance(&o.id)?["claims"] != 0 || o.cancelled || o.status == "refused" {
            return Ok(false);
        }
        if self.oversight_held(&o.attempt)? {
            self.event("oversight",json!({"action":"dispatchRefused","operation":o.id,"by":"coordinator",
                "attempt":o.attempt,"reasonCode":"security_hold","explanation":"The security hold won before issue."}))?;
            return Ok(false);
        }
        if self.locked || self.generation != o.generation {
            return self.block(o, "unavailable");
        }
        if o.witness.is_some() && !matches!(gate, Gate::Acknowledge(..)) {
            return Ok(false);
        }
        if o.proposal != *p || digest(&o.intent)? != o.digest {
            return self.block(o, "conflict");
        }
        if attempt != o.attempt || p.action == "inventory.lookup@1" {
            return self.block(o, "denied");
        }
        let sources = self.sources(attempt)?;
        o.evidence = a.evaluate(p, &o.subject, &sources, attempt, self.now);
        o.claim_revision = Some(a.revision);
        if !o.evidence.active {
            return self.block(o, "suspended");
        }
        if o.evidence.result["decision"] == "unavailable" || self.now >= o.expiry {
            return self.block(o, "unavailable");
        }
        let reviewers = o
            .reviews()
            .filter(|v| !v.confirmation)
            .map(|v| ("mayReview", v.human.as_str()));
        let sponsor = o
            .exception
            .as_ref()
            .map(|e| ("maySponsor", e.sponsor.as_str()));
        let checks = reviewers
            .chain(sponsor)
            .map(|(check, who)| (check, who.to_owned()))
            .collect::<Vec<_>>();
        for (check, who) in checks {
            let trace = self.human_record(o, &who, check);
            let unavailable = trace["result"]["decision"] == "unavailable";
            o.evidence.records.push(trace);
            if unavailable {
                return self.block(o, "unavailable");
            }
        }
        let exception = o.exception.as_ref().is_some_and(|e| {
            o.evidence.may_request
                && e.operation == o.id
                && e.payer == a.payer
                && e.ceiling == a.ceiling
                && self.now < e.expires
                && a.sponsors.contains(&e.sponsor)
                && a.human_check(p, &o.subject, &e.sponsor, "maySponsor", true, attempt)
        });
        if (o.evidence.result["decision"] != "allow" || o.exception.is_some()) && !exception {
            return self.block(o, "denied");
        }
        let (unit_limit, budget_limit) = a.limits(&o.attempt);
        if o.intent["capture"] != self.capture_terms()
            || o.intent["authority"] != a.basis(p.mode())
            || o.intent["sources"] != json!(sources)
            || o.intent["ceiling"] != a.ceiling
            || o.intent["payer"] != a.payer
            || o.intent["account"] != a.account
            || o.intent["units"] != unit_limit
            || o.intent["budgetMicros"] != budget_limit
        {
            return self.block(o, "conflict");
        }
        if a.personal && a.independent && a.reviewers.is_empty() {
            return self.block(o, "unavailable");
        }
        if !o.valid_review(a, self.now) {
            return self.block(o, "pending");
        }
        match gate {
            Gate::Acknowledge(key, signature) => {
                let expected = digest(&("reserve", o.digest.as_str(), o.revision, key.to_bytes()))?;
                if o.witness.as_deref() != Some(expected.as_str())
                    || key.verify_strict(expected.as_bytes(), signature).is_err()
                {
                    return Ok(false);
                }
            }
            Gate::Reserve(_) | Gate::Immediate => {
                if let Some(reason) = self.reserve(o)? {
                    return self.block(o, reason);
                }
                if let Gate::Reserve(key) = gate {
                    o.witness = Some(digest(&(
                        "reserve",
                        o.digest.as_str(),
                        o.revision,
                        key.to_bytes(),
                    ))?);
                    o.status = "reserved".into();
                    self.save(o, "reserved")?;
                    return Ok(false);
                }
            }
        }
        self.capture(o, false)?;
        ensure!(
            self.db.execute(
                "UPDATE balances SET issued=1 WHERE tenant=?1 AND op=?2 AND issued=0",
                params![a.tenant, o.id]
            )? == 1,
            "reservation lost"
        );
        o.status = "unknown".into();
        o.witness = None;
        o.revision += 1;
        self.save(o, "issued")?;
        Ok(true)
    }

    pub fn receipt(&self, o: &mut Operation, body: &Value) -> Result<bool> {
        let a = &self.a;
        let quarantine = |o: &mut Operation| -> Result<bool> {
            o.quarantined = true;
            self.event(
                "quarantined",
                json!({"operation":o.id,"evidenceDigest":digest(body)?}),
            )?;
            self.save(o, "receiptRefused")?;
            Ok(false)
        };
        let Ok(r) = serde_json::from_value::<Receipt>(body.clone()) else {
            return quarantine(o);
        };
        let balance = self.balance(&o.id)?;
        if r.tenant != a.tenant
            || r.provider_account != o.intent["account"]
            || r.operation_id != o.id
            || r.digest != o.digest
            || !crate::api::valid_id(&r.receipt_id)
            || balance["claims"] != 1
            || r.micros
                .is_some_and(|n| n > o.intent["ceiling"].as_u64().unwrap_or(0))
            || if r.closed {
                r.quantity != 0 || r.micros != Some(0)
            } else {
                r.quantity != o.proposal.arguments.quantity
            }
        {
            return quarantine(o);
        }
        let hash = digest(body)?;
        let seen: Option<String> = self
            .db
            .query_row(
                "SELECT evidence FROM receipts WHERE tenant=?1 AND account=?2 AND id=?3",
                params![a.tenant, r.provider_account, r.receipt_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(old) = seen {
            return if old == hash { Ok(true) } else { quarantine(o) };
        }
        if (o.status == "closed") != r.closed && o.status != "unknown"
            || (o.status == "completed" && r.micros.is_some_and(|n| balance["spentMicros"] != n))
        {
            return quarantine(o);
        }
        self.db.execute(
            "INSERT INTO receipts VALUES(?1,?2,?3,?4,?5)",
            params![a.tenant, r.provider_account, r.receipt_id, o.id, hash],
        )?;
        if matches!(o.status.as_str(), "completed" | "closed") {
            return Ok(true);
        }
        self.db.execute(
            "UPDATE balances SET units=0,settled=?3,held=CASE WHEN ?4 IS NULL THEN held ELSE 0 END,
            spent=coalesce(?4,spent) WHERE tenant=?1 AND op=?2 AND issued=1",
            params![
                a.tenant,
                o.id,
                i64::try_from(r.quantity)?,
                r.micros.map(i64::try_from).transpose()?
            ],
        )?;
        o.status = if r.closed {
            "closed"
        } else if r.micros.is_none() {
            "billing_pending"
        } else {
            "completed"
        }
        .into();
        o.revision += 1;
        self.capture(o, true)?;
        self.event(
            "receipt",
            json!({"operation":o.id,"receiptId":r.receipt_id,"digest":hash}),
        )?;
        self.save(
            o,
            if r.micros.is_some() {
                "settled"
            } else {
                "effectVerified"
            },
        )?;
        Ok(true)
    }
}
