//! Serialize claims, fences, ancestor ceilings and settlement. No network I/O
//! occurs in a transaction. This isolated trial does not open the site DB.
use super::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone)]
pub struct Coordinator(PathBuf);

impl Coordinator {
    pub fn open(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "private_absolute_journal_required");
        let coordinator = Self(path.to_owned());
        coordinator.db()?.execute_batch("CREATE TABLE IF NOT EXISTS model_budgets(
            tenant TEXT NOT NULL,id TEXT NOT NULL,policy TEXT NOT NULL,PRIMARY KEY(tenant,id)) STRICT;
        CREATE TABLE IF NOT EXISTS model_sessions(
            scope TEXT PRIMARY KEY, tenant TEXT NOT NULL, run TEXT NOT NULL, attempt TEXT NOT NULL,
            generation INTEGER NOT NULL, expires INTEGER NOT NULL, revoked INTEGER NOT NULL,
            evidence TEXT NOT NULL, UNIQUE(tenant,run,attempt)) STRICT;
        CREATE TABLE IF NOT EXISTS model_operations(
            operation TEXT PRIMARY KEY, scope TEXT NOT NULL, issued INTEGER NOT NULL, request TEXT NOT NULL,
            account TEXT NOT NULL, price TEXT NOT NULL, maximum TEXT NOT NULL, amount TEXT NOT NULL, observed TEXT,
            receipt TEXT, provider_request TEXT, invoice TEXT,
            UNIQUE(account,receipt), UNIQUE(account,provider_request)) STRICT;
        CREATE TABLE IF NOT EXISTS model_exposure(
            tenant TEXT NOT NULL,budget TEXT NOT NULL,operation TEXT NOT NULL,
            PRIMARY KEY(tenant,budget,operation)) STRICT;")?;
        Ok(coordinator)
    }

    fn db(&self) -> Result<Connection> {
        let db = Connection::open(&self.0)?;
        db.busy_timeout(Duration::from_millis(200))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(db)
    }

    pub fn create_budget(&self, tenant: &str, id: &str, budget: &Budget) -> Result<()> {
        ensure!(
            label(tenant)
                && label(id)
                && budget.ceiling.requests > 0
                && budget.ceiling.micros > 0
                && budget.ceiling.tokens > 0
                && budget.ceiling.outbound_bytes > 0
                && budget.concurrent > 0
                && budget.requests_per_minute > 0,
            "invalid_budget"
        );
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(parent) = &budget.parent {
            Self::budget(&tx, tenant, parent)?;
        }
        tx.execute(
            "INSERT INTO model_budgets VALUES(?,?,?)",
            params![tenant, id, serde_json::to_string(budget)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn budget(db: &Connection, tenant: &str, id: &str) -> Result<Budget> {
        let json: String = db.query_row(
            "SELECT policy FROM model_budgets WHERE tenant=? AND id=?",
            params![tenant, id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&json)?)
    }

    /// A newer attempt fences all preceding attempts for this run. Budget
    /// consumption and operation IDs survive every model or rights change.
    pub fn enroll(&self, session: &Session) -> Result<String> {
        session.route.validate()?;
        let b = &session.binding;
        ensure!(
            [
                &session.subject,
                &session.session,
                &b.owner,
                &b.actor,
                &b.tenant,
                &b.budget,
                &b.run,
                &b.attempt
            ]
            .into_iter()
            .all(|v| label(v))
                && is_hash(&session.rights_sha256)
                && b.expires_at > now()?
                && b.generation > 0
                && b.policy_revision > 0
                && b.grant_revision > 0,
            "unapproved_session"
        );
        let scope = session.scope()?;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::budget(&tx, &b.tenant, &b.budget)?;
        let revision = i64::try_from(b.generation)?;
        let max: i64 = tx.query_row(
            "SELECT coalesce(max(generation),0) FROM model_sessions WHERE tenant=? AND run=?",
            params![b.tenant, b.run],
            |r| r.get(0),
        )?;
        ensure!(revision > max, "stale_model_generation");
        tx.execute(
            "UPDATE model_sessions SET revoked=1 WHERE tenant=? AND run=?",
            params![b.tenant, b.run],
        )?;
        tx.execute(
            "INSERT INTO model_sessions VALUES(?,?,?,?,?,?,0,?)",
            params![
                scope,
                b.tenant,
                b.run,
                b.attempt,
                revision,
                b.expires_at.min(session.route.verified_until),
                serde_json::to_string(session)?
            ],
        )?;
        tx.commit()?;
        Ok(scope)
    }

    pub fn revoke(&self, scope: &str) -> Result<()> {
        ensure!(
            self.db()?
                .execute("UPDATE model_sessions SET revoked=1 WHERE scope=?", [scope])?
                == 1,
            "unknown_session"
        );
        Ok(())
    }

    fn check(db: &Connection, scope: &str, now: i64) -> Result<()> {
        ensure!(
            db.prepare("SELECT 1 FROM model_sessions WHERE scope=? AND revoked=0 AND expires>?")?
                .exists(params![scope, now])?,
            "session_fenced"
        );
        Ok(())
    }

    pub fn live(&self, scope: &str) -> Result<()> {
        Self::check(&self.db()?, scope, now()?)
    }

    /// Compute the entire ancestor path inside a single writer transaction.
    /// Every unresolved request counts toward concurrency until invoiced.
    fn reserve(
        db: &Connection,
        session: &Session,
        operation: &str,
        max: Amount,
        now: i64,
    ) -> Result<()> {
        let tenant = &session.binding.tenant;
        let mut id = session.binding.budget.clone();
        for _ in 0..32 {
            let policy = Self::budget(db, tenant, &id)?;
            let mut statement = db.prepare(
                "SELECT o.amount,o.issued,o.invoice IS NULL FROM model_exposure e
                JOIN model_operations o USING(operation) WHERE e.tenant=? AND e.budget=?",
            )?;
            let mut rows = statement.query(params![tenant, id])?;
            let mut total = max;
            let mut pending = 0u64;
            let mut recent = 0u64;
            while let Some(r) = rows.next()? {
                total = total.add(serde_json::from_str(&r.get::<_, String>(0)?)?)?;
                recent += u64::from(r.get::<_, i64>(1)? > now - 60);
                pending += u64::from(r.get::<_, bool>(2)?);
            }
            ensure!(policy.ceiling.covers(&total), "ancestor_budget_exhausted");
            ensure!(
                recent < u64::from(policy.requests_per_minute),
                "model_rate_limited"
            );
            ensure!(
                pending < u64::from(policy.concurrent),
                "model_concurrency_limited"
            );
            db.execute(
                "INSERT INTO model_exposure VALUES(?,?,?)",
                params![tenant, id, operation],
            )?;
            let Some(parent) = policy.parent else {
                return Ok(());
            };
            id = parent;
        }
        anyhow::bail!("model_budget_path_too_deep")
    }

    pub fn issue(&self, session: &Session, key: &str, message: &str) -> Result<Permit> {
        ensure!(
            !message.is_empty() && message.len() <= 16 * 1024 && !message.contains('\0'),
            "invalid_model_input"
        );
        let operation = session.operation(key)?;
        let scope = session.scope()?;
        let route = &session.route;
        let body = serde_jcs::to_vec(
            &json!({"model":route.model,"messages":[{"role":"user","content":message}],
            "max_completion_tokens":route.max_output_tokens,"stream":true,"stream_options":{"include_usage":true},
            "store":false,"prompt_cache_key":scope}),
        )?;
        ensure!(body.len() <= 65536, "oversize_model_input");
        let request = hex::encode(Sha256::digest(&body));
        let max = route.maximum(u64::try_from(body.len())?)?;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = now()?;
        Self::check(&tx, &scope, at)?;
        Self::reserve(&tx, session, &operation, max, at)?;
        tx.execute(
            "INSERT INTO model_operations(operation,scope,issued,request,account,price,maximum,amount)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
            params![
                operation,
                scope,
                at,
                request,
                route.provider_account,
                serde_json::to_string(route)?,
                serde_json::to_string(&max)?
            ],
        )?;
        tx.commit()?;
        Ok(Permit {
            operation,
            scope,
            route: digest(route)?,
            request,
            body,
        })
    }

    pub fn exposure(&self, operation: &str) -> Result<(Amount, bool)> {
        let (amount, pending): (String, bool) = self.db()?.query_row(
            "SELECT amount,invoice IS NULL FROM model_operations WHERE operation=?",
            [operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((serde_json::from_str(&amount)?, pending))
    }

    /// Revocation stops delivery, never reconciliation. A duplicate receipt
    /// is harmless and disagreement cannot rewrite a completed settlement.
    pub fn settle(&self, invoice: &Signed<Invoice>) -> Result<bool> {
        let i = &invoice.payload;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row=tx.query_row("SELECT price,maximum,request,invoice,observed FROM model_operations WHERE operation=?",
            [&i.operation],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
                r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?))).optional()?.context("unknown_model_operation")?;
        let route: Route = serde_json::from_str(&row.0)?;
        let max: Amount = serde_json::from_str(&row.1)?;
        invoice.verify(INVOICE_DOMAIN, &route.key()?)?;
        ensure!(
            i.request_sha256 == row.2
                && i.price_revision == route.price.revision
                && i.model == route.model
                && i.provider_account == route.provider_account
                && label(&i.receipt)
                && label(&i.provider_request),
            "invoice_mismatch"
        );
        let signed = serde_json::to_string(invoice)?;
        if let Some(old) = row.3 {
            ensure!(old == signed, "conflicting_invoice");
            return Ok(false);
        }
        let amount = route.charge(i.native, max.outbound_bytes)?;
        ensure!(
            max.covers(&amount) && i.charged_micros == amount.micros,
            "provider_charge_mismatch"
        );
        if let Some(observed) = row.4 {
            let (provider, native, reported): (String, Tokens, Option<u64>) =
                serde_json::from_str(&observed)?;
            ensure!(
                provider == i.provider_request
                    && reported.is_none_or(|total| total == amount.tokens)
                    && [
                        (native.input, i.native.input),
                        (native.output, i.native.output),
                        (native.cache_read, i.native.cache_read),
                        (native.cache_write, i.native.cache_write),
                        (native.reasoning, i.native.reasoning)
                    ]
                    .into_iter()
                    .all(|(known, billed)| known.is_none() || known == billed),
                "observed_usage_conflict"
            );
        }
        tx.execute("UPDATE model_operations SET receipt=?,provider_request=?,invoice=?,amount=? WHERE operation=?",
            params![i.receipt,i.provider_request,signed,serde_json::to_string(&amount)?,i.operation])?;
        tx.commit()?;
        Ok(true)
    }
}

impl Guard for Coordinator {
    fn check(&self, scope: &str) -> Result<()> {
        self.live(scope)
    }
    fn observe(&self, event: Observation<'_>) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous:Option<String>=tx.query_row(
            "SELECT observed FROM model_operations WHERE operation=? AND scope=? AND invoice IS NULL",
            params![event.operation,event.scope],|r|r.get(0))?;
        if let Some(bytes) = previous {
            let (id, prior, total): (String, Tokens, Option<u64>) = serde_json::from_str(&bytes)?;
            ensure!(
                id == event.provider
                    && (total.is_none() || total == event.reported_total)
                    && (prior == event.counters
                        || prior
                            == Tokens {
                                cache_in_input: event.counters.cache_in_input,
                                reasoning_in_output: event.counters.reasoning_in_output,
                                ..Default::default()
                            }),
                "conflicting_model_observation"
            );
        }
        let record =
            serde_json::to_string(&(event.provider, event.counters, event.reported_total))?;
        tx.execute(
            "UPDATE model_operations SET observed=? WHERE operation=?",
            params![record, event.operation],
        )?;
        tx.commit()?;
        Ok(())
    }
}
