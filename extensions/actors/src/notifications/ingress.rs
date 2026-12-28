use super::*;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum State {
    Open,
    Resolved,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    pub kind: String,
    pub severity: String,
    pub episode: String,
    pub revision: i64,
    pub state: State,
    #[serde(rename = "bindingDigest")]
    pub binding_digest: Option<String>,
}

#[derive(Deserialize)]
struct Batch {
    version: String,
    alerts: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Alert {
    status: String,
    labels: BTreeMap<String, String>,
    fingerprint: String,
    starts_at: String,
}

struct Source<'a> {
    binding: &'a Binding,
    reviewed: Option<String>,
    severity: &'a str,
    series: String,
    started: String,
    revision: i64,
    resolved: bool,
    synthetic: bool,
}

impl Sender {
    /// The publisher name comes only from the authenticated leaf mapping.
    pub(super) fn event(&mut self, p: &str, event: &Event, at: i64) -> Result<Value> {
        ensure!(
            valid_id(&event.episode) && (1..=9_007_199_254_740_991).contains(&event.revision),
            "invalid episode or revision"
        );
        self.write(at, |db, def| {
            let b = def.by_source(p, &event.kind)?;
            ensure!(
                b.r#match.kind != "cluster.alert" && event.kind == b.r#match.kind,
                "unbound kind"
            );
            let reviewed = if event.kind == "oversight.incident" {
                let pin = event
                    .binding_digest
                    .as_ref()
                    .context("missing route review")?;
                ensure!(wire::valid_digest(pin), "invalid route review");
                Some(pin.clone())
            } else {
                ensure!(
                    event.binding_digest.is_none(),
                    "unexpected oversight fields"
                );
                None
            };
            ingest(
                db,
                def,
                Source {
                    binding: b,
                    reviewed,
                    severity: &event.severity,
                    series: digest(&(p, &b.scope, &b.component, &event.kind, &event.episode))?,
                    started: String::new(),
                    revision: event.revision,
                    resolved: event.state == State::Resolved,
                    synthetic: false,
                },
                at,
            )
        })
    }

    pub(super) fn batch(&mut self, p: &str, bytes: &[u8], at: i64) -> Result<Value> {
        let batch: Batch = serde_json::from_slice(bytes)?;
        ensure!(
            batch.version == "4"
                && (1..=100).contains(&batch.alerts.len())
                && self.def.by_source(p, "cluster.alert").is_ok(),
            "invalid cluster source"
        );
        let mut out = vec![];
        for item in batch.alerts {
            // Each member is a separate transaction. No label, annotation,
            // supplied receiver, URL or alert body goes into a delivery.
            let parsed = (|| -> Result<_> {
                let a: Alert = serde_json::from_value(item)?;
                ensure!(valid_id(&a.fingerprint), "malformed fingerprint");
                let instant = OffsetDateTime::parse(&a.starts_at, &Rfc3339)?.unix_timestamp_nanos();
                ensure!(instant >= 0, "invalid start");
                let resolved = match a.status.as_str() {
                    "firing" => false,
                    "resolved" => true,
                    _ => bail!("unknown state"),
                };
                let severity = a
                    .labels
                    .get("severity")
                    .context("missing severity")?
                    .clone();
                ensure!(
                    severity == "critical"
                        || (severity == "warning"
                            && Active::load(
                                &self.db,
                                &self.def.by_source(p, "cluster.alert")?.component,
                                None
                            )?
                            .warning),
                    "unbound severity"
                );
                Ok((a.fingerprint, format!("{instant:025}"), resolved, severity))
            })();
            let Ok((fingerprint, started, resolved, severity)) = parsed else {
                out.push(json!({"error":"unbound"}));
                continue;
            };
            out.push(self.write(at, |db, def| {
                let b = def.by_source(p, "cluster.alert")?;
                ingest(
                    db,
                    def,
                    Source {
                        binding: b,
                        reviewed: None,
                        severity: &severity,
                        series: digest(&(p, &b.scope, &b.component, fingerprint))?,
                        started,
                        revision: if resolved { 2 } else { 1 },
                        resolved,
                        synthetic: false,
                    },
                    at,
                )
            })?);
        }
        Ok(json!({"alerts":out}))
    }

    pub(super) fn test_contact(&mut self, c: &str, who: &str, at: i64) -> Result<Value> {
        self.write(at, |db, def| {
            let b = def.by_component(c)?;
            let count: i64 = db.query_row(
                "SELECT count(*) FROM episodes WHERE component=? AND synthetic=1",
                [c],
                |r| r.get(0),
            )?;
            let receipt = ingest(
                db,
                def,
                Source {
                    binding: b,
                    reviewed: None,
                    severity: "critical",
                    series: digest(&("test", c, count))?,
                    started: String::new(),
                    revision: 1,
                    resolved: false,
                    synthetic: true,
                },
                at,
            )?;
            record(
                db,
                b,
                at,
                "testRequested",
                json!({"by":who,"reason":"synthetic-test","receipt":receipt}),
            )?;
            Ok(receipt)
        })
    }

    pub(super) fn acknowledge(
        &mut self,
        c: &str,
        (who, backup): (&str, bool),
        id: &str,
        revision: i64,
        reason: &str,
        at: i64,
    ) -> Result<()> {
        ensure!(valid_id(who) && valid_id(reason), "missing attribution");
        self.write(at,|db,def|{
            let a=Active::load(db,c,None)?;
            ensure!(!a.disabled && (!a.bypass_primary || backup) && db.execute("UPDATE episodes SET state='acknowledged'
                WHERE component=? AND ref=? AND revision=? AND state IN ('open','unacknowledged') AND synthetic=0",
                params![c,id,revision])?==1,"stale or unauthorized acknowledgment");
            stop(db,def,id,at,"human-acknowledged")?;
            record(db,&a.binding,at,"acknowledged",json!({"deliveryRef":id,"revision":revision,
                "by":who,"backup":backup,"reason":reason,"routeRevision":def.route.revision}))
        })
    }
}

pub(super) fn stop(
    db: &Connection,
    def: &Definition,
    id: &str,
    at: i64,
    reason: &str,
) -> Result<()> {
    let mut q = db.prepare("SELECT id FROM sends WHERE episode=? AND state='queued'")?;
    let ids: Vec<String> = q
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for send in ids {
        db.execute("UPDATE sends SET state='suppressed' WHERE id=?", [&send])?;
        super::delivery::audit(db, def, &send, at, "suppressed", reason)?;
    }
    Ok(())
}

fn ingest(db: &Connection, def: &Definition, src: Source<'_>, at: i64) -> Result<Value> {
    let c = &src.binding.component;
    let active = Active::load(db, c, None)?;
    let b = &active.binding;
    ensure!(
        !active.disabled
            && (src.severity == b.r#match.severity
                || (active.warning && src.severity == "warning")),
        "binding disabled or severity unavailable"
    );
    if let Some(pin) = &src.reviewed
        && !src.resolved
    {
        ensure!(pin == &active.pin(def)?, "reviewed routing changed");
    }
    let current = db
        .query_row(
            "SELECT ref,started,revision,state,severity FROM episodes
        WHERE component=? AND series=? ORDER BY started DESC,revision DESC LIMIT 1",
            params![c, src.series],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let reference = digest(&(&src.series, &src.started, src.severity))?;
    let reply = |id: &str| json!({"deliveryRef":id});
    if let Some((old, start, rev, state, severity)) = current {
        if src.started < start {
            // Never leak a newer alert's receipt to a late resolution.
            return Ok(reply(&reference));
        }
        if src.started == start {
            if let Some(pin) = &src.reviewed {
                ensure!(
                    db.prepare("SELECT 1 FROM reviewed_bindings WHERE episode=? AND digest=?")?
                        .exists(params![old, pin])?,
                    "wrong episode review"
                );
            }
            if src.revision < rev || state == "resolved" {
                return Ok(reply(&old));
            }
            if src.revision == rev {
                ensure!(
                    severity == src.severity && !src.resolved,
                    "conflicting revision"
                );
                return Ok(reply(&old));
            }
            if src.resolved || severity == src.severity {
                let next = if src.resolved { "resolved" } else { &state };
                db.execute(
                    "UPDATE episodes SET revision=?,state=? WHERE ref=?",
                    params![src.revision, next, old],
                )?;
                if src.resolved {
                    stop(db, def, &old, at, "source-resolved")?;
                }
                record(
                    db,
                    b,
                    at,
                    next,
                    json!({"deliveryRef":old,"revision":src.revision,
                    "reason":if src.resolved{"source-resolved"}else{"coalesced-repeat"}}),
                )?;
                return Ok(reply(&old));
            }
            ensure!(
                severity == "warning" && src.severity == "critical",
                "unbound severity transition"
            );
        }
        if state != "resolved" {
            db.execute("UPDATE episodes SET state='superseded' WHERE ref=?", [&old])?;
            stop(db, def, &old, at, "superseded")?;
        }
    }
    if let Some(pin) = &src.reviewed {
        ensure!(pin == &active.pin(def)?, "wrong route review");
    }
    let state = if src.resolved { "resolved" } else { "open" };
    db.execute(
        "INSERT INTO episodes VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        params![
            reference,
            c,
            src.series,
            src.started,
            src.revision,
            state,
            src.severity,
            at,
            def.route.revision,
            b.revision,
            src.synthetic
        ],
    )?;
    if let Some(pin) = &src.reviewed {
        db.execute(
            "INSERT INTO reviewed_bindings VALUES(?,?)",
            params![reference, pin],
        )?;
    }
    record(
        db,
        b,
        at,
        state,
        json!({"deliveryRef":reference,"bindingDigest":src.reviewed,"revision":src.revision,"severity":src.severity,
        "routeRevision":def.route.revision,"reason":if src.resolved{"resolution-before-opening"}else{"matched-binding"}}),
    )?;
    if !src.resolved {
        for (i, (_, delay)) in def.route.steps().enumerate() {
            if src.synthetic && i != 0 {
                break;
            }
            schedule(
                db,
                def,
                b,
                &reference,
                (i as i64, at + delay),
                at,
                src.synthetic,
            )?;
        }
    }
    Ok(reply(&reference))
}

pub(super) fn schedule(
    db: &Connection,
    def: &Definition,
    b: &Binding,
    reference: &str,
    step: (i64, i64),
    at: i64,
    synthetic: bool,
) -> Result<()> {
    let (i, due) = step;
    let stage = def.route.stage(i)?;
    let targets = if synthetic {
        BTreeMap::from([("webhook".to_owned(), format!("test/{}", b.component))])
    } else {
        b.destinations[stage].clone()
    };
    for (channel, target) in targets {
        let id = digest(&(reference, stage, &channel, &target, b.revision))?;
        db.execute(
            "INSERT INTO sends(id,episode,stage,channel,target,binding,due,state)
            VALUES(?,?,?,?,?,?,?,'queued')",
            params![id, reference, i, channel, target, b.revision, due],
        )?;
        super::delivery::audit(db, def, &id, at, "queued", "scheduled")?;
    }
    Ok(())
}
