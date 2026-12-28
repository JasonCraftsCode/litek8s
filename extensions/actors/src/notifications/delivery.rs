use super::admin::masked;
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Notice {
    pub id: String,
    pub delivery_ref: String,
    pub provider_ref: String,
    pub channel: String,
    pub target: String,
    pub severity: String,
    pub message: String,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Outcome {
    Accepted,
    Delivered,
    Failed,
    Uncertain,
    Retryable,
    Answered,
}
impl Outcome {
    fn code(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Retryable => "retryable",
            Self::Answered => "answered",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Callback {
    pub id: String,
    pub provider_ref: String,
    pub event: String,
    pub outcome: Outcome,
}

struct Pending {
    id: String,
    episode: String,
    component: String,
    stage: i64,
    channel: String,
    target: String,
    severity: String,
    synthetic: bool,
    attempts: i64,
}

pub(super) fn audit(
    db: &Connection,
    def: &Definition,
    id: &str,
    at: i64,
    outcome: &str,
    reason: &str,
) -> Result<()> {
    let (component,binding,stage,target,mut entry)=db.query_row(
        "SELECT e.component,s.binding,s.stage,s.target,s.episode,s.provider,s.channel,s.attempts,e.revision,e.rule,e.severity,s.due,e.synthetic
         FROM sends s JOIN episodes e ON s.episode=e.ref WHERE s.id=?",[id],|r|{
            Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,
                json!({"id":id,"reason":reason,"deliveryRef":r.get::<_,String>(4)?,"providerRef":r.get::<_,Option<String>>(5)?,
                    "channel":r.get::<_,String>(6)?,"attempt":r.get::<_,i64>(7)?,"revision":r.get::<_,i64>(8)?,
                    "routeRevision":r.get::<_,i64>(9)?,"severity":r.get::<_,String>(10)?,"due":r.get::<_,i64>(11)?,
                    "synthetic":r.get::<_,bool>(12)?})))
        })?;
    let b = Active::load(db, &component, Some(binding))?.binding;
    entry["stage"] = json!(def.route.stage(stage)?);
    entry["masked"] = json!(masked(&component, &target)?);
    record(db, &b, at, outcome, entry)
}

fn advance(db: &Connection, def: &Definition, id: &str, at: i64) -> Result<()> {
    // A provider accepting, answering or timing out is not definitive failure.
    // Advancing only the next stage keeps all later absolute deadlines intact.
    let (ep, index): (String, i64) =
        db.query_row("SELECT episode,stage FROM sends WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let changed = db.execute(
        "UPDATE sends SET due=?1 WHERE episode=?2 AND stage=?3+1 AND state='queued'
        AND attempts=0 AND due>?1 AND NOT EXISTS(
        SELECT 1 FROM sends WHERE episode=?2 AND stage=?3 AND state!='failed')",
        params![at, ep, index],
    )?;
    if changed > 0 {
        audit(db, def, id, at, "escalated", "all-channels-failed")?;
    }
    Ok(())
}

fn issue(db: &Connection, def: &Definition, p: Pending, at: i64) -> Result<Option<Notice>> {
    let active = Active::load(db, &p.component, None)?;
    let b = &active.binding;
    let stage = def.route.stage(p.stage)?;
    db.execute(
        "UPDATE sends SET binding=? WHERE id=? AND state='queued'",
        params![b.revision, p.id],
    )?;
    let stale = !p.synthetic
        && b.r#match.kind == "oversight.incident"
        && !db
            .prepare("SELECT 1 FROM reviewed_bindings WHERE episode=? AND digest=?")?
            .exists(params![p.episode, active.pin(def)?])?;
    let reason = if stale {
        Some("reviewed-binding-changed")
    } else if active.disabled {
        Some("disabled")
    } else if at < active.muted_until {
        Some("muted")
    } else if p.severity == "warning" && !active.warning {
        Some("severity-withdrawn")
    } else {
        None
    };
    if let Some(reason) = reason {
        db.execute("UPDATE sends SET state='suppressed' WHERE id=?", [&p.id])?;
        audit(db, def, &p.id, at, "suppressed", reason)?;
        return Ok(None);
    }
    if stage == OPERATOR && p.attempts == 0 {
        db.execute(
            "UPDATE episodes SET state='unacknowledged' WHERE ref=? AND state='open'",
            [&p.episode],
        )?;
        audit(db, def, &p.id, at, "unacknowledged", "escalation-exhausted")?;
    }
    let mut failed = None;
    if p.synthetic {
        ensure!(
            p.target == format!("test/{}", p.component) && p.channel == "webhook",
            "unapproved test"
        );
    } else if b.destinations[stage].get(&p.channel) != Some(&p.target) {
        failed = Some("binding-replaced");
    } else if active.bypass_primary && !matches!(stage, "backup" | OPERATOR) {
        failed = Some("implicated-responder");
    } else if active.excluded.contains(&p.target) {
        failed = Some("ineligible-contact");
    }
    let mut categories = vec![("total", active.total_limit)];
    match p.channel.as_str() {
        "sms" => categories.push(("sms", active.sms_limit)),
        "voice" => categories.push(("voice", active.voice_limit)),
        _ => {}
    }
    for (category, limit) in &categories {
        let used = db
            .query_row(
                "SELECT units FROM spend WHERE publisher=? AND day=? AND category=?",
                params![b.publisher, at / 86400, category],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        if used >= *limit {
            failed = Some("publisher-budget-exhausted");
        }
    }
    if let Some(reason) = failed {
        db.execute("UPDATE sends SET state='failed' WHERE id=?", [&p.id])?;
        audit(db, def, &p.id, at, "failed", reason)?;
        advance(db, def, &p.id, at)?;
        return Ok(None);
    }
    for (category, _) in categories {
        db.execute(
            "INSERT INTO spend VALUES(?,?,?,1) ON CONFLICT(publisher,day,category)
            DO UPDATE SET units=units+1",
            params![b.publisher, at / 86400, category],
        )?;
    }
    let provider = digest(&("local", &p.id, p.attempts + 1))?;
    // Crash after this commit is uncertain. Nothing retries this row unless a
    // receiver definitively rejects this attempt or confirms no effect.
    ensure!(
        db.execute(
            "UPDATE sends SET provider=?,attempts=attempts+1,state='uncertain',binding=?
        WHERE id=? AND state='queued'",
            params![provider, b.revision, p.id]
        )? == 1,
        "concurrent claim"
    );
    audit(db, def, &p.id, at, "uncertain", "reserved-before-send")?;
    Ok(Some(Notice {
        id: p.id,
        delivery_ref: p.episode,
        provider_ref: provider,
        channel: p.channel,
        target: p.target,
        severity: p.severity,
        message: "Open the authenticated source and review this reference.".into(),
    }))
}

impl Sender {
    pub(super) fn claim(&mut self, at: i64) -> Result<Option<Notice>> {
        self.write(at,|db,def|{
            loop{
                let row=db.query_row("SELECT s.id,s.episode,e.component,s.stage,s.channel,s.target,e.severity,e.synthetic,s.attempts
                    FROM sends s JOIN episodes e ON e.ref=s.episode WHERE s.due<=? AND s.state='queued'
                    AND e.state IN ('open','unacknowledged') ORDER BY s.due,s.stage,s.channel,s.id LIMIT 1",[at],
                    |r|Ok(Pending{id:r.get(0)?,episode:r.get(1)?,component:r.get(2)?,stage:r.get(3)?,
                        channel:r.get(4)?,target:r.get(5)?,severity:r.get(6)?,synthetic:r.get(7)?,attempts:r.get(8)?})).optional()?;
                let Some(p)=row else{return Ok(None)};
                if let Some(n)=issue(db,def,p,at)?{return Ok(Some(n));}
            }
        })
    }

    pub(super) fn settle(&mut self, n: &Notice, outcome: Outcome, at: i64) -> Result<()> {
        self.write(at, |db, def| {
            let (state, attempts, ep): (String, i64, String) = db.query_row(
                "SELECT s.state,s.attempts,e.state FROM sends s
                JOIN episodes e ON e.ref=s.episode WHERE s.id=? AND s.provider=?",
                params![n.id, n.provider_ref],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            if state != "uncertain" {
                return Ok(());
            }
            let (next, why) = match outcome {
                Outcome::Retryable
                    if attempts < 3 && matches!(ep.as_str(), "open" | "unacknowledged") =>
                {
                    let due = at + if attempts == 1 { 5 } else { 15 };
                    db.execute("UPDATE sends SET due=? WHERE id=?", params![due, n.id])?;
                    ("queued", "definitive-rejection-backoff")
                }
                Outcome::Retryable => ("failed", "retry-limit-or-closed"),
                Outcome::Uncertain => ("uncertain", "missing-or-invalid-receipt"),
                Outcome::Accepted | Outcome::Delivered | Outcome::Failed => {
                    (outcome.code(), "provider-reply")
                }
                Outcome::Answered => bail!("voice answer requires a callback"),
            };
            db.execute("UPDATE sends SET state=? WHERE id=?", params![next, n.id])?;
            audit(db, def, &n.id, at, next, why)?;
            if next == "failed" {
                advance(db, def, &n.id, at)?;
            }
            Ok(())
        })
    }

    pub(super) fn callback(&mut self, c: &str, cb: &Callback, at: i64) -> Result<()> {
        ensure!(
            valid_id(&cb.event)
                && matches!(
                    cb.outcome,
                    Outcome::Delivered | Outcome::Answered | Outcome::Failed
                ),
            "invalid callback"
        );
        self.write(at, |db, def| {
            db.execute("INSERT INTO callbacks VALUES(?,?)", params![c, cb.event])?;
            ensure!(
                db.execute(
                    "UPDATE sends SET state=?1 WHERE id=?2 AND provider=?3
                AND episode IN (SELECT ref FROM episodes WHERE component=?4)
                AND state IN ('accepted','uncertain') AND (?1!='answered' OR channel='voice')",
                    params![cb.outcome.code(), cb.id, cb.provider_ref, c]
                )? == 1,
                "unmatched callback"
            );
            audit(
                db,
                def,
                &cb.id,
                at,
                cb.outcome.code(),
                "authenticated-callback",
            )?;
            if cb.outcome == Outcome::Failed {
                advance(db, def, &cb.id, at)?;
            }
            Ok(())
        })
    }
}
