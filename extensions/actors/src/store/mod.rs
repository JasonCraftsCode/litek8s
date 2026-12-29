//! All mutable authority and accounting decisions pass through one immediate
//! SQLite transaction. An issued row is permanent, even if its caller dies.
pub mod capture;
pub mod children;
mod effects;
pub use effects::Gate;
pub(crate) mod oversight;
#[cfg(feature = "postgres")]
pub mod postgres;
pub mod recovery;
pub mod retirement;
use crate::{
    contract::{Proposal, digest},
    domain::{Authority, Evaluation, INVENTORY, SUPPORT},
    identity::Caller,
    policy::{Catalog, Change, Evidence},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet as Set, path::Path, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vote {
    pub human: String,
    pub digest: String,
    pub revision: u64,
    pub confirmation: bool,
    pub expires: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Exception {
    pub sponsor: String,
    pub operation: String,
    pub payer: String,
    pub ceiling: u64,
    pub expires: i64,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub subject: String,
    pub attempt: String,
    pub proposal: Proposal,
    pub revision: u64,
    pub intent: Value,
    pub digest: String,
    pub status: String,
    pub evidence: Evaluation,
    pub expiry: i64,
    pub vote: Option<Vote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_reviews: Vec<Vote>,
    pub exception: Option<Exception>,
    pub claim_revision: Option<u64>,
    pub cancelled: bool,
    pub quarantined: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    captures: Vec<String>,
    pub witness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) acknowledgment: Option<String>,
    pub generation: i64,
}
impl Operation {
    pub fn order(&self) -> Value {
        json!({"operationId":self.id,"tenant":self.intent["tenant"],"providerAccount":self.intent["account"],
           "digest":self.digest,"order":self.proposal.target.order,"revision":self.proposal.target.revision,
           "warehouse":self.proposal.target.warehouse,"sku":self.proposal.arguments.sku,
           "quantity":self.proposal.arguments.quantity,"generation":self.generation})
    }
    pub fn status(&self) -> Value {
        json!({"operationId":self.id,"requestId":self.id,"status":self.status,"digest":self.digest,
            "revision":self.revision,"cancelled":self.cancelled,"expires":self.expiry})
    }
    pub fn preview(&self) -> Value {
        let mut v = self.status();
        v["intent"] = self.intent.clone();
        v["ordinaryDecision"] = self.evidence.result.clone();
        v["mayRequestException"] = json!(self.evidence.may_request);
        v["reviewer"] = self.intent["authority"]["review"].clone();
        v["ownerConfirmation"] = json!(self.vote.as_ref().is_some_and(|v| v.confirmation));
        v["reviewQuorum"] = json!(
            self.intent["authority"]["reviewQuorum"]
                .as_u64()
                .unwrap_or(1)
        );
        v["independentVotes"] = json!(self.reviews().filter(|v| !v.confirmation).count());
        v["checks"] = json!(self.evidence.records);
        v
    }
    pub fn reviewable(&self, a: &Authority, who: &str) -> bool {
        let who = a.person(who);
        a.human(who)
            && a.reviewers.contains(who)
            && a.issuer_role(who, "reviewer")
            && who != self.subject
            && self.exception.as_ref().is_none_or(|e| e.sponsor != who)
    }
    pub(crate) fn reviews(&self) -> impl Iterator<Item = &Vote> {
        self.prior_reviews.iter().chain(self.vote.iter())
    }
    fn valid_independent(&self, a: &Authority, v: &Vote, now: i64) -> bool {
        !v.confirmation
            && v.digest == self.digest
            && now < v.expires
            && self.reviewable(a, &v.human)
            && a.human_check(
                &self.proposal,
                &self.subject,
                &v.human,
                "mayReview",
                true,
                &self.attempt,
            )
    }
    pub fn valid_review(&self, a: &Authority, now: i64) -> bool {
        let Some(last) = self.vote.as_ref() else {
            return false;
        };
        if now >= self.expiry || self.intent["authority"] != a.basis(self.proposal.mode()) {
            return false;
        }
        if last.confirmation {
            return a.personal
                && !a.independent
                && self.prior_reviews.is_empty()
                && a.quorum() == 1
                && self.exception.is_none()
                && last.digest == self.digest
                && now < last.expires
                && a.human(&last.human)
                && a.owners.get(SUPPORT) == Some(&last.human);
        }
        let mut people = Set::new();
        self.prior_reviews.len() + 1 == a.quorum()
            && self
                .reviews()
                .all(|v| people.insert(a.person(&v.human)) && self.valid_independent(a, v, now))
    }
    pub fn permits_exception(&self, a: &Authority, who: &str, now: i64, operation: &str) -> bool {
        !a.personal
            && !a.suspended
            && a.human(who)
            && a.can_invoke(&self.subject)
            && self.intent["authority"] == a.basis(self.proposal.mode())
            && self.evidence.may_request
            && who != self.subject
            && a.sponsors.contains(who)
            && self.id == operation
            && self.claim_revision.is_none()
            && self.expiry > now
            && a.human_check(
                &self.proposal,
                &self.subject,
                who,
                "maySponsor",
                true,
                &self.attempt,
            )
    }
}
// A pre-review v2 journal can be upgraded additively. Never reconstruct
// a lost ledger as empty when a reviewed run was already journaled.
fn migrate_reviews(db: &Connection) -> Result<()> {
    if !db.table_exists(None, "review_runs")? {
        let previous:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM audit WHERE json_extract(payload,'$.kind')='reviewRequested')",[],|r|r.get(0))?;
        ensure!(!previous, "missing review ledger");
        db.execute_batch(
            "CREATE TABLE review_runs(
            tenant TEXT NOT NULL,run TEXT NOT NULL,record TEXT NOT NULL,
            PRIMARY KEY(tenant,run))",
        )?;
    }
    Ok(())
}

pub struct Journal {
    #[cfg(feature = "postgres")]
    remote: Option<postgres::Remote>,
    vault: Option<capture::Vault>,
    pub(crate) db: Connection,
}
pub struct Site<'a> {
    vault: Option<&'a capture::Vault>,
    pub db: &'a Connection,
    pub a: Authority,
    pub now: i64,
    pub generation: i64,
    pub locked: bool,
    activated: Option<String>,
}
impl Journal {
    pub(crate) fn is_local(&self) -> bool {
        #[cfg(feature = "postgres")]
        {
            self.remote.is_none()
        }
        #[cfg(not(feature = "postgres"))]
        {
            true
        }
    }

    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path).context("open actor journal")?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!((0..=2).contains(&version), "unsupported journal schema");
        if version == 0 {
            tx.execute_batch(include_str!("../../migrations/001.sql"))?;
        }
        if version < 2 {
            tx.execute_batch(include_str!("../../migrations/002-children.sql"))?;
            tx.pragma_update(None, "user_version", 2)?;
        }
        migrate_reviews(&tx)?;
        crate::runner::Queue::migrate(&tx)?;
        oversight::index(&tx)?;
        recovery::check_schema(&tx)?;
        tx.commit()?;
        Ok(Self {
            db,
            vault: None,
            #[cfg(feature = "postgres")]
            remote: None,
        })
    }
    pub fn enroll(&self, a: &Authority) -> Result<()> {
        self.enroll_with_retirement_key(a, None)
    }
    pub fn write<T>(
        &mut self,
        tenant: &str,
        now: i64,
        apply: impl FnOnce(&mut Site<'_>) -> Result<T>,
    ) -> Result<T> {
        #[cfg(feature = "postgres")]
        let version = self
            .remote
            .as_ref()
            .map(|remote| remote.read(tenant, &mut self.db))
            .transpose()?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (raw, generation, locked): (String, i64, bool) = tx.query_row(
            "SELECT facts,generation,locked FROM sites WHERE tenant=?1",
            [tenant],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        retirement::require_active(&raw)?;
        let a: Authority = serde_json::from_str(&raw)?;
        ensure!(a.tenant == tenant, "tenant mismatch");
        let original_mapping = a.mapping().map(str::to_owned);
        let mut site = Site {
            db: &tx,
            a,
            now,
            generation,
            locked,
            activated: None,
            vault: self.vault.as_ref(),
        };
        if let Some(vault) = site.vault.filter(|v| v.policy.tenant == tenant) {
            // Retention cannot block reconciliation or cancellation.
            if vault.purge(now).is_err() {
                site.event("retentionAlert", json!({"level":vault.policy.level}))?;
            }
        }
        let out = apply(&mut site)?;
        ensure!(
            site.a.mapping() == site.activated.as_deref().or(original_mapping.as_deref()),
            "mapping change requires review"
        );
        let updated = serde_json::to_string(&site.a)?;
        if raw != updated {
            ensure!(site.a.tenant == tenant && !locked, "authority locked");
            tx.execute(
                "UPDATE sites SET facts=?2 WHERE tenant=?1",
                params![tenant, updated],
            )?;
            site.event("authority",json!({"revision":site.a.revision,"ownershipRevision":site.a.owner_revision,
                "grants":site.a.revision_of_grants,"suspended":site.a.suspended,"factsDigest":digest(&site.a)?}))?;
        }
        tx.commit()?;
        #[cfg(feature = "postgres")]
        if let Some(remote) = &self.remote {
            remote.publish(tenant, version, &mut self.db)?;
        }
        Ok(out)
    }
}
impl Site<'_> {
    /// Obtain the inputs in a short read transaction, then call
    /// Catalog::prefetch *after* Journal::write returns.
    pub fn policy_inputs(
        &self,
        p: &Proposal,
        subject: &str,
        attempt: &str,
        additional: &[(&str, &str)],
    ) -> Result<Vec<Value>> {
        p.validate()?;
        let subject = self.a.person(subject);
        ensure!(
            !self.locked
                && self.a.can_invoke(subject)
                && !self.a.suspended
                && self.now < self.a.expires
                && self.a.revision >= self.a.minimum,
            "inactive authority"
        );
        let mut inputs = self
            .a
            .policy_inputs(p, subject, &self.sources(attempt)?, attempt);
        for &(check, actor) in additional {
            let actor = self.a.person(actor);
            ensure!(
                self.a.human(actor)
                    && match check {
                        "mayReview" => self.a.reviewers.contains(actor),
                        "maySponsor" => self.a.sponsors.contains(actor),
                        "mayAcceptOwnership" => true,
                        _ => false,
                    },
                "unknown human permission check"
            );
            inputs.push(self.a.policy_input(
                p,
                subject,
                check,
                json!({"type":"human","id":actor,"rights":[check]}),
                attempt,
            ));
        }
        Ok(inputs)
    }

    /// Supply an already compiled catalog and opaque prefetched answers for
    /// this transaction alone. An absent or wrong pin never selects a default.
    pub fn bind_policy(
        &mut self,
        catalog: std::sync::Arc<Catalog>,
        evidence: Evidence,
    ) -> Result<()> {
        self.a.bind(catalog, evidence, self.now)
    }

    /// Return the replacement to the caller only through Journal::write.
    /// A failed commit leaves the previously loaded catalog untouched.
    pub fn activate_policy(
        &mut self,
        current: &Catalog,
        change: Change,
        digest: &str,
        reviewer: &Caller,
    ) -> Result<Catalog> {
        ensure!(
            !self.locked
                && self.a.mapping() == Some(current.digest())
                && self.a.human(&reviewer.subject)
                && self.a.person(&reviewer.subject) == reviewer.subject,
            "policy change unavailable"
        );
        let mut next = current.clone();
        let event = next.activate(change, digest, reviewer, self.now)?;
        self.a.pin(&next)?;
        self.activated = Some(next.digest().to_owned());
        self.event("policyActivated", event)?;
        Ok(next)
    }

    pub fn event(&self, kind: &str, mut evidence: Value) -> Result<()> {
        // Human-entered justifications and executable policy sources belong
        // in the authorized review object, never in the export stream.
        if matches!(
            kind,
            "governanceProposed" | "governanceRevoked" | "governanceActivated"
        ) {
            if let Some(reason) = evidence.as_object_mut().and_then(|m| m.remove("reason")) {
                evidence["reasonDigest"] = json!(digest(&reason)?);
            }
            if let Some(catalog) = evidence["amendment"].get("catalog") {
                evidence["amendment"] = json!({"type":"catalog","revision":catalog["revision"],"digest":digest(catalog)?});
            }
        }
        let (pos, prev): (i64, String) = self
            .db
            .query_row(
                "SELECT position,digest FROM audit WHERE tenant=?1 ORDER BY position DESC LIMIT 1",
                [&self.a.tenant],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        let body = json!({"tenant":self.a.tenant,"position":pos+1,"previous":prev,"at":self.now,"kind":kind,"evidence":evidence});
        self.db.execute(
            "INSERT INTO audit VALUES(?1,?2,?3,?4,?5)",
            params![
                self.a.tenant,
                pos + 1,
                prev,
                digest(&body)?,
                body.to_string()
            ],
        )?;
        Ok(())
    }
    pub fn events(&self, after: i64) -> Result<Value> {
        let mut previous: String = if after == 0 {
            String::new()
        } else {
            self.db
                .query_row(
                    "SELECT digest FROM audit WHERE tenant=?1 AND position=?2",
                    params![self.a.tenant, after],
                    |row| row.get(0),
                )
                .optional()?
                .context("invalid cursor")?
        };
        let mut stmt=self.db.prepare("SELECT payload,digest,previous,position FROM audit WHERE tenant=?1 AND position>?2 ORDER BY position LIMIT 256")?;
        let mut rows = stmt.query(params![self.a.tenant, after])?;
        let mut items = vec![];
        let mut pos = after;
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let payload = row.get::<_, String>(0)?;
            // Leave headroom for JSON envelopes below the HTTP response cap.
            bytes += payload.len() + 128;
            if bytes > 900 * 1024 {
                ensure!(!items.is_empty(), "oversized event");
                break;
            }
            let v: Value = serde_json::from_str(&payload)?;
            let hash: String = row.get(1)?;
            pos = pos.checked_add(1).context("cursor overflow")?;
            ensure!(
                row.get::<_, i64>(3)? == pos
                    && v["position"] == pos
                    && v["tenant"] == self.a.tenant
                    && row.get::<_, String>(2)? == previous
                    && v["previous"] == previous
                    && digest(&v)? == hash,
                "event gap or corrupt event"
            );
            previous = hash;
            items.push(json!({"event":v,"digest":previous}));
        }
        Ok(json!({"items":items,"cursor":pos,"head":previous}))
    }
    pub fn get(&self, id: &str) -> Result<Operation> {
        let raw: String = self
            .db
            .query_row(
                "SELECT data FROM operations WHERE tenant=?1 AND id=?2",
                params![self.a.tenant, id],
                |r| r.get(0),
            )
            .context("unknown operation")?;
        Ok(serde_json::from_str(&raw)?)
    }
    pub fn save(&self, o: &Operation, kind: &str) -> Result<()> {
        ensure!(o.intent["tenant"] == self.a.tenant, "wrong tenant");
        ensure!(
            self.db.execute(
                "UPDATE operations SET data=?3,state=?4 WHERE tenant=?1 AND id=?2",
                params![self.a.tenant, o.id, serde_json::to_string(o)?, o.status]
            )? == 1,
            "operation unavailable"
        );
        self.event(
            kind,
            json!({"operation":o.id,"subject":o.subject,"attempt":o.attempt,
            "digest":o.digest,"revision":o.revision,"status":o.status,"decision":o.evidence.result,
            "reservation":o.witness,"expires":o.expiry,"generation":o.generation,
            "claimRevision":o.claim_revision,"review":o.vote,"priorReviews":o.prior_reviews,"authority":o.intent["authority"],
            "checks":o.evidence.records,
            "destination":INVENTORY,"payer":self.a.payer,"balances":self.balance(&o.id)?}),
        )
    }
    pub fn sources(&self, attempt: &str) -> Result<Set<String>> {
        let mut s = self
            .db
            .prepare("SELECT source FROM sources WHERE tenant=?1 AND attempt=?2")?;
        Ok(s.query_map(params![self.a.tenant, attempt], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn read(&self, attempt: &str, source: &str, recipient: &str) -> Result<()> {
        ensure!(
            !self.locked
                && self
                    .a
                    .sources
                    .get(source)
                    .is_some_and(|d| d.contains(recipient)),
            "source denied"
        );
        self.db.execute(
            "INSERT OR IGNORE INTO sources VALUES(?1,?2,?3)",
            params![self.a.tenant, attempt, source],
        )?;
        self.event(
            "read",
            json!({"attempt":attempt,"source":source,"recipient":recipient}),
        )
    }
    pub fn inherit(&self, parent: &str, child: &str, recipient: &str) -> Result<()> {
        for source in self.sources(parent)? {
            self.read(child, &source, recipient)?;
        }
        Ok(())
    }
    pub fn child(&self, key: &str, cap: u64) -> Result<bool> {
        ensure!(
            !self.locked && !self.a.suspended && self.a.accepted(SUPPORT),
            "creation denied"
        );
        let existing=self.db.query_row("SELECT reserved AND NOT retired FROM children WHERE tenant=?1 AND root=?2 AND request_key=?3",
            params![self.a.tenant,SUPPORT,key],|r|r.get::<_,bool>(0)).optional()?;
        if let Some(win) = existing {
            return Ok(win);
        }
        let (count, _) = self.children()?;
        let win = u64::try_from(count)? < cap;
        self.db.execute(
            "INSERT INTO children(tenant,root,request_key,owner,reserved) VALUES(?1,?2,?3,?4,?5)",
            params![self.a.tenant, SUPPORT, key, self.a.owners[SUPPORT], win],
        )?;
        self.event(
            "child",
            json!({"root":SUPPORT,"requestKeyDigest":digest(&key)?,"reserved":win}),
        )?;
        Ok(win)
    }
    pub fn children(&self) -> Result<(i64, Option<String>)> {
        Ok(self.db.query_row(
            "SELECT count(*),min(owner) FROM children WHERE tenant=?1 AND root=?2 AND reserved",
            params![self.a.tenant, SUPPORT],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    pub fn plan(&self, id: &str, who: &str, p: Proposal, attempt: &str) -> Result<Operation> {
        p.validate()?;
        let who = self.a.person(who);
        let sources = self.sources(attempt)?;
        let evidence = self.a.evaluate(&p, who, &sources, attempt, self.now);
        let status = if self.locked {
            "unavailable"
        } else if !evidence.active {
            "suspended"
        } else {
            match evidence.result["decision"].as_str() {
                Some("allow") => "pending",
                Some("deny") => "denied",
                _ => "unavailable",
            }
        };
        let expiry = self.now + 300;
        let (units, budget) = self.a.limits(attempt);
        let intent = json!({"tenant":self.a.tenant,"operation":id,"actor":SUPPORT,"version":1,"schema":"v1alpha1",
            "initiator":who,"represented":self.a.represented(who,attempt),"proposal":p,"attempt":attempt,"generation":self.generation,
            "destination":INVENTORY,"account":self.a.account,"payer":self.a.payer,"ceiling":self.a.ceiling,
            "units":units,"budgetMicros":budget,"sources":sources,"expires":expiry,"authority":self.a.basis(p.mode()),
            "capture":self.capture_terms(),"reversible":false,"exception":null});
        Ok(Operation {
            id: id.into(),
            subject: who.into(),
            attempt: attempt.into(),
            proposal: p,
            revision: 1,
            digest: digest(&intent)?,
            intent,
            status: status.into(),
            evidence,
            expiry,
            vote: None,
            prior_reviews: Vec::new(),
            exception: None,
            claim_revision: None,
            cancelled: false,
            quarantined: false,
            captures: vec![],
            witness: None,
            acknowledgment: None,
            generation: self.generation,
        })
    }
    pub fn propose(&self, id: &str, who: &str, p: Proposal, attempt: &str) -> Result<Operation> {
        let who = self.a.person(who);
        ensure!(!self.locked && self.a.can_invoke(who), "invocation denied");
        let scope = digest(&(who, SUPPORT, who, "operations"))?;
        let found: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM operations WHERE tenant=?1 AND scope=?2 AND request_key=?3",
                params![self.a.tenant, scope, p.request_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(key) = found {
            let o = self.get(&key)?;
            ensure!(o.proposal == p && o.attempt == attempt, "conflict");
            return Ok(o);
        }
        let o = self.plan(id, who, p, attempt)?;
        self.db.execute(
            "INSERT INTO operations VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                self.a.tenant,
                id,
                scope,
                o.proposal.request_key,
                who,
                attempt,
                o.status,
                serde_json::to_string(&o)?
            ],
        )?;
        self.save(&o, "proposed")?;
        Ok(o)
    }
    fn human_record(&self, o: &Operation, who: &str, check: &str) -> Value {
        let eligible = self.a.human(who)
            && match check {
                "mayReview" => self.a.reviewers.contains(who),
                "maySponsor" => self.a.sponsors.contains(who),
                _ => false,
            };
        let rights = if eligible { vec![check] } else { vec![] };
        let input = self.a.policy_input(
            &o.proposal,
            &o.subject,
            check,
            json!({"type":"human","id":who,"rights":rights}),
            &o.attempt,
        );
        self.a.check_record(&input, self.now)
    }

    pub fn sponsor(&self, o: &mut Operation, who: &str) -> Result<()> {
        ensure!(
            !self.locked
                && !o.cancelled
                && o.generation == self.generation
                && o.exception.is_none()
                && o.vote.is_none()
                && o.status == "denied"
                && o.permits_exception(&self.a, who, self.now, &o.id),
            "sponsorship denied"
        );
        let sources = self.sources(&o.attempt)?;
        let live = self
            .a
            .evaluate(&o.proposal, &o.subject, &sources, &o.attempt, self.now);
        ensure!(
            live.may_request
                && o.intent["sources"] == json!(sources)
                && o.intent["payer"] == self.a.payer
                && o.intent["ceiling"] == self.a.ceiling,
            "sponsorship denied"
        );
        o.evidence = live;
        let trace = self.human_record(o, who, "maySponsor");
        o.evidence.records.push(trace);
        let ex = Exception {
            sponsor: who.into(),
            operation: o.id.clone(),
            payer: self.a.payer.clone(),
            ceiling: self.a.ceiling,
            expires: o.expiry,
            reason: "Exceeds parent access".into(),
        };
        o.intent["exception"] = json!(ex);
        o.digest = digest(&o.intent)?;
        o.exception = Some(ex);
        o.revision += 1;
        o.status = "pending".into();
        self.save(o, "sponsored")
    }
    pub fn decide(
        &self,
        o: &mut Operation,
        who: &str,
        revision: u64,
        expected: &str,
        decision: &str,
        fresh: bool,
    ) -> Result<bool> {
        ensure!(o.revision == revision && o.digest == expected, "conflict");
        let who = self.a.person(who);
        let confirmation = decision == "confirm";
        let mut review = None;
        let authorized = if confirmation {
            self.a.personal
                && !self.a.independent
                && o.exception.is_none()
                && self.a.owners.get(SUPPORT).map(String::as_str) == Some(who)
                && self.a.human(who)
        } else if decision == "answer" {
            who == o.subject
        } else {
            let trace = self.human_record(o, who, "mayReview");
            let allowed = o.reviewable(&self.a, who) && trace["result"]["decision"] == "allow";
            review = Some(trace);
            allowed
        };
        if self.locked
            || !authorized
            || !fresh
            || self.now >= o.expiry
            || o.status != "pending"
            || (decision == "approve"
                && (o.prior_reviews.iter().any(|v| {
                    self.a.person(&v.human) == who || !o.valid_independent(&self.a, v, self.now)
                }) || o.prior_reviews.len() >= self.a.quorum()))
            || (confirmation && (!o.prior_reviews.is_empty() || self.a.quorum() != 1))
            || o.vote.as_ref().is_some_and(|vote| self.now < vote.expires)
            || o.intent["authority"] != self.a.basis(o.proposal.mode())
        {
            self.event(
                "reviewRefused",
                json!({"operation":o.id,"subject":who,"eligibility":review}),
            )?;
            return Ok(false);
        }
        let evidence = self.a.evaluate(
            &o.proposal,
            &o.subject,
            &self.sources(&o.attempt)?,
            &o.attempt,
            self.now,
        );
        if !evidence.active
            || !(evidence.result["decision"] == "allow"
                || (evidence.may_request && o.exception.is_some()))
        {
            return Ok(false);
        }
        o.evidence = evidence;
        if let Some(record) = review {
            o.evidence.records.push(record);
        }
        match decision {
            "refuse" => o.status = "refused".into(),
            "answer" => {}
            "approve" | "confirm" => {
                let vote = Vote {
                    human: who.into(),
                    digest: o.digest.clone(),
                    revision: self.a.revision,
                    confirmation,
                    expires: o.expiry,
                };
                if o.prior_reviews.len() + 1 == self.a.quorum() {
                    o.vote = Some(vote);
                    o.status = "approved".into();
                } else {
                    o.prior_reviews.push(vote);
                }
            }
            _ => anyhow::bail!("invalid decision"),
        }
        o.revision += 1;
        self.save(o, decision)?;
        Ok(true)
    }
}
