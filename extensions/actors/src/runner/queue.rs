//! Coordinator half. Mutations use a revision compare-and-swap and append
//! the resulting record in the same statement. No Kubernetes dependencies.
use super::*;
use rusqlite::{Connection, params};
use serde_json::json;

pub struct Queue;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Observation {
    pub generation: i64,
    pub revision: i64,
    pub observed_at: i64,
    pub event: Event,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum Event {
    Registered {
        job_uid: String,
        account_uid: String,
    },
    Starting,
    Running {
        pod_uid: String,
        pod_name: String,
        guard_expiry: i64,
        grant_revision: u64,
        access: crate::pods::Access,
    },
    Exited {
        success: bool,
    },
    Fence,
    Cleaned,
}

impl Assignment {
    pub(super) fn report(&self, event: Event, now: i64) -> Observation {
        Observation {
            generation: self.generation,
            revision: self.revision,
            observed_at: now,
            event,
        }
    }
    fn stop(&mut self, reason: Outcome) {
        if !matches!(self.phase, Phase::Stopping | Phase::Cleaned) {
            self.activation_withheld = matches!(self.phase, Phase::Assigned | Phase::Registered);
            self.phase = Phase::Stopping;
            self.outcome = Some(reason);
            self.valid_until = 0;
        }
    }
    fn apply(&mut self, o: Observation, now: i64) -> Result<()> {
        ensure!(
            self.revision == o.revision && self.generation == o.generation,
            "stale assignment revision"
        );
        ensure!(
            o.observed_at >= self.observed_at
                && (now.saturating_sub(MAX_LEASE - 1)..=now).contains(&o.observed_at),
            "stale observation"
        );
        ensure!(self.phase != Phase::Cleaned, "already cleaned");
        if self.deadline <= now && !matches!(self.phase, Phase::Stopping) {
            self.stop(Outcome::Expired);
            return Ok(());
        }
        self.observed_at = o.observed_at;
        match o.event {
            Event::Registered {
                job_uid,
                account_uid,
            } => {
                ensure!(
                    self.phase == Phase::Assigned
                        && identifier(&job_uid)
                        && identifier(&account_uid),
                    "cannot register"
                );
                self.job_uid = Some(job_uid);
                self.account_uid = Some(account_uid);
                self.phase = Phase::Registered;
            }
            Event::Starting => {
                ensure!(self.phase == Phase::Registered, "cannot activate");
                self.phase = Phase::Starting;
            }
            Event::Running {
                pod_uid,
                pod_name,
                guard_expiry,
                grant_revision,
                access,
            } => {
                ensure!(
                    matches!(self.phase, Phase::Starting | Phase::Ready),
                    "cannot bind Pod"
                );
                ensure!(
                    guard_expiry > now && identifier(&pod_uid) && identifier(&pod_name),
                    "invalid Pod evidence"
                );
                if access != crate::pods::Access::FullControl
                    || grant_revision == 0
                    || self.grant_revision.is_some_and(|old| old != grant_revision)
                    || self.pod_uid.as_ref().is_some_and(|v| v != &pod_uid)
                    || self.pod_name.as_ref().is_some_and(|v| v != &pod_name)
                {
                    self.stop(Outcome::Fenced);
                    return Ok(());
                }
                self.phase = Phase::Ready;
                self.grant_revision = Some(grant_revision);
                self.pod_uid = Some(pod_uid);
                self.pod_name = Some(pod_name);
                self.valid_until = self
                    .deadline
                    .min(guard_expiry)
                    .min(o.observed_at.saturating_add(MAX_LEASE));
            }
            Event::Exited { success } => {
                ensure!(
                    matches!(self.phase, Phase::Starting | Phase::Ready),
                    "not running"
                );
                self.stop(if success {
                    Outcome::Succeeded
                } else {
                    Outcome::Failed
                });
            }
            Event::Fence => self.stop(Outcome::Fenced),
            Event::Cleaned => {
                ensure!(self.phase == Phase::Stopping, "not stopped");
                self.phase = Phase::Cleaned;
            }
        }
        Ok(())
    }

    fn save(&mut self, db: &Connection) -> Result<()> {
        let prev = self.revision;
        self.revision = prev.checked_add(1).context("revision overflow")?;
        let updated = db.execute(
            "UPDATE actor_attempts SET revision=?1,record=?2,active=?3
            WHERE tenant=?4 AND attempt=?5 AND revision=?6",
            params![
                self.revision,
                serde_json::to_string(self)?,
                self.phase != Phase::Cleaned,
                self.tenant,
                self.attempt,
                prev
            ],
        )?;
        ensure!(updated == 1, "stale assignment");
        Ok(())
    }
}

pub(super) fn load(db: &Connection, tenant: &str, id: &str) -> Result<Assignment> {
    let data: String = db.query_row(
        "SELECT record FROM actor_attempts WHERE tenant=?1 AND attempt=?2",
        params![tenant, id],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&data)?)
}

impl Queue {
    pub fn migrate(db: &Connection) -> Result<()> {
        db.execute_batch("
            CREATE TABLE IF NOT EXISTS actor_attempts(
              tenant TEXT NOT NULL,attempt TEXT NOT NULL,run TEXT NOT NULL,generation INTEGER NOT NULL,
              revision INTEGER NOT NULL,active INTEGER NOT NULL,record TEXT NOT NULL,
              PRIMARY KEY(tenant,attempt),UNIQUE(tenant,run,generation));
            CREATE UNIQUE INDEX IF NOT EXISTS current_attempt ON actor_attempts(tenant,run) WHERE active=1;
            CREATE TABLE IF NOT EXISTS attempt_events(
              tenant TEXT NOT NULL,sequence INTEGER NOT NULL,record TEXT NOT NULL,
              PRIMARY KEY(tenant,sequence));
            CREATE TRIGGER IF NOT EXISTS attempt_created AFTER INSERT ON actor_attempts BEGIN
              INSERT INTO attempt_events SELECT NEW.tenant,COALESCE(MAX(sequence),0)+1,NEW.record
                FROM attempt_events WHERE tenant=NEW.tenant;
            END;
            CREATE TRIGGER IF NOT EXISTS attempt_changed AFTER UPDATE ON actor_attempts BEGIN
              INSERT INTO attempt_events SELECT NEW.tenant,COALESCE(MAX(sequence),0)+1,NEW.record
                FROM attempt_events WHERE tenant=NEW.tenant;
            END;
            CREATE TABLE IF NOT EXISTS gateway_nonces(
              tenant TEXT NOT NULL,nonce TEXT NOT NULL,expires INTEGER NOT NULL,
              PRIMARY KEY(tenant,nonce));
            CREATE INDEX IF NOT EXISTS gateway_nonce_expiry ON gateway_nonces(tenant,expires);")?;
        Ok(())
    }

    /// Only call after authorization. The coordinator supplies immutable
    /// placement and generation from enrollment, never from the actor.
    pub fn enqueue(db: &Connection, tenant: &str, request: Value, now: i64) -> Result<Value> {
        let r: Request = serde_json::from_value(request)?;
        ensure!(
            r.deadline > now && r.deadline <= now.saturating_add(MAX_DURATION),
            "invalid deadline"
        );
        let mut a = Assignment {
            tenant: tenant.into(),
            run: r.run,
            attempt: r.attempt,
            generation: r.generation,
            deadline: r.deadline,
            placement: r.placement,
            template_digest: String::new(),
            revision: 1,
            phase: Phase::Assigned,
            job_uid: None,
            account_uid: None,
            pod_uid: None,
            pod_name: None,
            grant_revision: None,
            activation_withheld: false,
            observed_at: now,
            valid_until: 0,
            outcome: None,
        };
        a.template_digest = a.digest()?;
        a.validate()?;
        let inserted=db.execute(
            "INSERT INTO actor_attempts(tenant,attempt,run,generation,revision,active,record)
             SELECT ?1,?2,?3,?4,1,1,?5 WHERE
             (SELECT COUNT(*) FROM actor_attempts WHERE tenant=?1 AND active=1)<64 AND
             NOT EXISTS(SELECT 1 FROM actor_attempts WHERE tenant=?1 AND run=?3 AND generation>=?4)",
            params![tenant,a.attempt,a.run,a.generation,serde_json::to_string(&a)?])?;
        ensure!(inserted == 1, "stale generation or queue full");
        Ok(serde_json::to_value(a)?)
    }

    pub fn assignments(db: &Connection, tenant: &str, now: i64) -> Result<Value> {
        Self::list(db, tenant, Some(now))
    }

    /// Evidence collectors never renew, expire or cancel assignments. The
    /// snapshot is an observation target, not a dispatch authorization.
    pub(crate) fn snapshot(db: &Connection, tenant: &str) -> Result<Value> {
        Self::list(db, tenant, None)
    }

    fn list(db: &Connection, tenant: &str, now: Option<i64>) -> Result<Value> {
        let records: Vec<String> = db
            .prepare("SELECT record FROM actor_attempts WHERE tenant=?1 AND active=1 ORDER BY run")?
            .query_map([tenant], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut items = Vec::new();
        for record in records {
            let mut a: Assignment = serde_json::from_str(&record)?;
            if now.is_some_and(|t| a.deadline <= t) && a.phase != Phase::Stopping {
                a.stop(Outcome::Expired);
                a.save(db)?;
            }
            items.push(a);
        }
        let cursor: i64 = db.query_row(
            "SELECT COALESCE(MAX(sequence),0) FROM attempt_events WHERE tenant=?1",
            [tenant],
            |r| r.get(0),
        )?;
        Ok(json!({"cursor":cursor,"items":items}))
    }

    pub fn observe(
        db: &Connection,
        tenant: &str,
        id: &str,
        observation: Value,
        now: i64,
    ) -> Result<Value> {
        let mut a = load(db, tenant, id)?;
        a.apply(serde_json::from_value(observation)?, now)?;
        a.save(db)?;
        Ok(serde_json::to_value(a)?)
    }

    // Check before the Cleaned transition, in the same journal transaction.
    // A missing mount, lagging update, or key rotation must leave the old
    // assignment intact so a later poll can present refreshed evidence.
    pub(crate) fn verify_cleanup(
        db: &Connection,
        tenant: &str,
        attempt: &str,
        now: i64,
        evidence: impl FnOnce() -> Result<(Value, Value)>,
    ) -> Result<()> {
        let a = load(db, tenant, attempt)?;
        ensure!(a.phase == Phase::Stopping, "inactive cleanup");
        if a.activation_withheld {
            return a.validate();
        }
        let (keys, proofs) = evidence()?;
        management::destroyed(&a, &proofs[attempt], &keys, now)
    }

    pub(crate) fn verify_exit(
        db: &Connection,
        tenant: &str,
        attempt: &str,
        proof: &str,
        keys: &Value,
        now: i64,
        success: bool,
    ) -> Result<()> {
        let a = load(db, tenant, attempt)?;
        let outcome = management::verified_exit(&a, proof, keys, now)?;
        ensure!(
            success == (outcome == Outcome::Succeeded),
            "unverified exit"
        );
        Ok(())
    }

    /// Never reopen dispatch or override a cancellation. Only the separate
    /// site's signed terminal observation can resolve a fence/exit race.
    pub(crate) fn reconcile_exit(
        db: &Connection,
        tenant: &str,
        attempt: &str,
        proof: &str,
        keys: &Value,
        now: i64,
    ) -> Result<Option<Assignment>> {
        let mut a = load(db, tenant, attempt)?;
        if !a.awaiting_exit(now) {
            return Ok(None);
        }
        let Ok(outcome) = management::verified_exit(&a, proof, keys, now) else {
            return Ok(None);
        };
        a.outcome = Some(outcome);
        a.save(db)?;
        Ok(Some(a))
    }

    /// Bind a previously observed Pod for destruction checks only. Missing
    /// or unverifiable evidence leaves the assignment stopped and unbound.
    pub(crate) fn bind_stopping(
        db: &Connection,
        tenant: &str,
        attempt: &str,
        proof: &str,
        keys: &Value,
        now: i64,
    ) -> Result<Option<Assignment>> {
        let mut a = load(db, tenant, attempt)?;
        let Ok(receipt) = management::stopped_receipt(&a, proof, keys, now) else {
            return Ok(None);
        };
        a.pod_uid = Some(receipt.uid);
        a.pod_name = Some(receipt.name);
        a.grant_revision = Some(receipt.revision);
        a.save(db)?;
        Ok(Some(a))
    }

    pub fn ready(db: &Connection, tenant: &str, attempt: &str, now: i64) -> Result<Assignment> {
        let a = load(db, tenant, attempt)?;
        ensure!(a.is_ready(now), "attempt unready");
        Ok(a)
    }

    pub fn get(db: &Connection, tenant: &str, run: &str) -> Result<Value> {
        let data:String=db.query_row(
            "SELECT record FROM actor_attempts WHERE tenant=?1 AND run=?2 ORDER BY generation DESC LIMIT 1",
            params![tenant,run],|r|r.get(0))?;
        Ok(serde_json::from_str(&data)?)
    }

    pub fn cancel(db: &Connection, tenant: &str, run: &str) -> Result<Value> {
        let mut a: Assignment = serde_json::from_value(Self::get(db, tenant, run)?)?;
        if !matches!(a.phase, Phase::Cleaned | Phase::Stopping) {
            a.stop(Outcome::Cancelled);
            a.save(db)?;
        }
        Ok(serde_json::to_value(a)?)
    }
}
