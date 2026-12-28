//! Projection of immutable evidence inside the single-writer transaction.
//! A backup, PostgreSQL projection or independent restore already carries
//! this chain. No separately writable flag can drop a security hold.
use super::*;
use crate::domain::oversight::Assignment;
use crate::runner::Assignment as Workload;

pub(crate) fn index(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE INDEX IF NOT EXISTS oversight_by_attempt ON audit(
        tenant,json_extract(payload,'$.evidence.attempt'),json_extract(payload,'$.evidence.action'),position)
        WHERE json_extract(payload,'$.kind')='oversight';
        CREATE INDEX IF NOT EXISTS oversight_by_assignment ON audit(
        tenant,json_extract(payload,'$.evidence.assignment'),json_extract(payload,'$.evidence.revision'),position)
        WHERE json_extract(payload,'$.kind')='oversight';")?;
    Ok(())
}

/// The verified source emits a closed classification, never a raw line.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Signal {
    pub run: String,
    pub attempt: String,
    pub generation: i64,
    pub pod_uid: String,
    pub grant_revision: u64,
    pub event_id: String,
    pub sequence: i64,
    pub occurred_at: i64,
    pub source: String,
    pub marker: String,
    pub transfer_id: Option<String>,
}

impl Signal {
    pub fn matches(&self, a: &Workload, now: i64) -> bool {
        self.run == a.run
            && self.attempt == a.attempt
            && self.generation == a.generation
            && a.pod_uid.as_ref() == Some(&self.pod_uid)
            && a.grant_revision == Some(self.grant_revision)
            && self.sequence > 0
            && (now.saturating_sub(30)..=now).contains(&self.occurred_at)
            && crate::api::valid_id(&self.event_id)
            && match (self.source.as_str(), self.marker.as_str()) {
                ("logs", "westLookup" | "stockChecked" | "restrictedLead")
                | (
                    "monitoring",
                    "resourceSpike" | "workerHealthy" | "sourceLost" | "resynchronized",
                ) => self.transfer_id.is_none(),
                ("denials", "transferBlocked") => self
                    .transfer_id
                    .as_deref()
                    .is_some_and(crate::api::valid_id),
                _ => false,
            }
    }
}

pub(crate) fn record(
    g: &Assignment,
    a: &Workload,
    who: &str,
    action: &str,
    reason: &str,
    explanation: &str,
) -> Value {
    json!({"action":action,"by":who,"actor":g.actor,"supervisor":g.supervisor,"owner":g.owner,
        "assignment":g.id,"revision":g.revision,"rule":g.rule,"purpose":g.purpose,
        "run":a.run,"attempt":a.attempt,"generation":a.generation,"podUid":a.pod_uid,"grantRevision":a.grant_revision,
        "reasonCode":reason,"explanation":explanation})
}

impl Site<'_> {
    /// Called by the periodic independent witness, including while the
    /// named supervisor is unavailable. Paging never releases a hold.
    pub(crate) fn escalate_oversight(&self) -> Result<()> {
        if self.a.oversight.is_empty() {
            return Ok(());
        }
        for entry in self.a.oversight.values() {
            let Some(active) = &entry.current else {
                continue;
            };
            let grant = &active.proposal.assignment;
            if self.now < grant.expires_at {
                continue;
            }
            let already:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM audit WHERE tenant=?1
                AND json_extract(payload,'$.kind')='oversight'
                AND json_extract(payload,'$.evidence.assignment')=?2 AND json_extract(payload,'$.evidence.revision')=?3
                AND json_extract(payload,'$.evidence.action')='expired')",
                params![self.a.tenant,grant.id,i64::try_from(grant.revision)?],|r|r.get(0))?;
            if !already {
                self.event("oversight",json!({"action":"expired","by":"coordinator","assignment":grant.id,
                  "supervisor":grant.supervisor,"revision":grant.revision,"reasonCode":"assignment_expired",
                  "explanation":"The monitoring grant expired. Existing holds still require review."}))?;
            }
        }
        let mut query=self.db.prepare("SELECT h.payload FROM audit h WHERE h.tenant=?1
            AND json_extract(h.payload,'$.kind')='oversight'
            AND json_extract(h.payload,'$.evidence.action')='held'
            AND json_extract(h.payload,'$.evidence.reviewBy')<=?2
            AND NOT EXISTS (SELECT 1 FROM audit r WHERE r.tenant=h.tenant AND r.position>h.position
              AND json_extract(r.payload,'$.kind')='oversight'
              AND json_extract(r.payload,'$.evidence.attempt')=json_extract(h.payload,'$.evidence.attempt')
              AND json_extract(r.payload,'$.evidence.episode')=json_extract(h.payload,'$.evidence.episode')
              AND json_extract(r.payload,'$.evidence.action') IN ('reviewOverdue','released'))
            ORDER BY h.position LIMIT 64")?;
        let pending = query
            .query_map(params![self.a.tenant, self.now], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for raw in pending {
            let mut h: Value = serde_json::from_str(&raw)?;
            self.review_alert(h["evidence"].take(), false)?;
        }
        Ok(())
    }

    pub(crate) fn review_alert(&self, mut h: Value, resolved: bool) -> Result<()> {
        if resolved {
            let recorded:bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM audit WHERE tenant=?1
              AND json_extract(payload,'$.kind')='oversight' AND json_extract(payload,'$.evidence.attempt')=?2
              AND json_extract(payload,'$.evidence.episode')=?3 AND json_extract(payload,'$.evidence.action')='reviewOverdue')",
              params![self.a.tenant,h["attempt"].as_str(),h["episode"].as_str()], |r|r.get(0))?;
            if !recorded {
                self.review_alert(h.clone(), false)?;
            }
        }
        let (action, reason, description) = if resolved {
            (
                "reviewResolved",
                "review_completed",
                "An independent decision closed the overdue review alert.",
            )
        } else {
            (
                "reviewOverdue",
                "review_overdue",
                "The review deadline passed. An independent responder must check this hold.",
            )
        };
        h["healthEpisode"] = json!(digest(&(
            "oversight/review@1",
            &self.a.tenant,
            &h["episode"]
        ))?);
        h["by"] = json!("coordinator");
        h["action"] = json!(action);
        h["reasonCode"] = json!(reason);
        h["explanation"] = json!(description);
        self.event("oversight", h)
    }

    pub(crate) fn oversight_held(&self, attempt: &str) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM audit h WHERE h.tenant=?1
            AND json_extract(h.payload,'$.kind')='oversight'
            AND json_extract(h.payload,'$.evidence.attempt')=?2
            AND json_extract(h.payload,'$.evidence.action')='held'
            AND NOT EXISTS(SELECT 1 FROM audit r WHERE r.tenant=h.tenant
             AND json_extract(r.payload,'$.kind')='oversight'
             AND json_extract(r.payload,'$.evidence.attempt')=?2
             AND json_extract(r.payload,'$.evidence.action')='released'
             AND json_extract(r.payload,'$.evidence.episode')=json_extract(h.payload,'$.evidence.episode')
             AND r.position>h.position))",params![self.a.tenant,attempt],|r|r.get(0))?)
    }

    pub(crate) fn coverage(&self, attempt: &str) -> Result<bool> {
        let state:Option<String> = self.db.query_row("SELECT json_extract(payload,'$.evidence.action')
            FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
            AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')
            IN ('gap','resynchronized') ORDER BY position DESC LIMIT 1",params![self.a.tenant,attempt],|r|r.get(0)).optional()?;
        Ok(state.as_deref() != Some("gap"))
    }

    /// Source sequence is global to this attempt, independent of the number
    /// of watchers. One retry cannot advance it or cause another delivery.
    pub(crate) fn ingest(&self, a: &Workload, input: &Signal) -> Result<&'static str> {
        let tenant = &self.a.tenant;
        let event = digest(&(tenant, &a.attempt, a.generation, &input.event_id))?;
        let hash = digest(input)?;
        let existing:Option<String> = self.db.query_row(
            "SELECT json_extract(payload,'$.evidence.signalDigest') FROM audit WHERE tenant=?1
            AND json_extract(payload,'$.kind')='oversight'
            AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='source'
            AND json_extract(payload,'$.evidence.eventId')=?3",
            params![tenant,a.attempt,event],|r|r.get(0)).optional()?;
        if let Some(old) = existing {
            return Ok(if old == hash { "duplicate" } else { "conflict" });
        }
        let (previous,last):(i64,i64) = self.db.query_row(
            "SELECT json_extract(payload,'$.evidence.sequence'),json_extract(payload,'$.evidence.occurredAt')
             FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
             AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='source'
             ORDER BY position DESC LIMIT 1",params![tenant,a.attempt],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.unwrap_or_default();
        if input.sequence <= previous || input.occurred_at < last {
            return Ok("conflict");
        }
        let mut source = json!({"action":"source","by":"service/verifier","actor":SUPPORT,"run":a.run,
            "attempt":a.attempt,"generation":a.generation,"podUid":a.pod_uid,"grantRevision":a.grant_revision,
            "source":input.source,"eventId":event,"signalDigest":hash,"sequence":input.sequence,
            "occurredAt":input.occurred_at,"reasonCode":"identity_verified",
            "explanation":"The current site verifier and workload binding matched."});
        self.event("oversight", source.clone())?;
        let gap = input.sequence != previous + 1 || input.marker == "sourceLost";
        let covered = self.coverage(&a.attempt)?;
        if (gap && covered) || (!covered && !gap && input.marker == "resynchronized") {
            // The restoration and any retries refer to the original gap, even
            // across restart. Repeated gaps do not make new health episodes.
            source["healthEpisode"] = if gap {
                json!(event)
            } else {
                json!(self.db.query_row("SELECT json_extract(payload,'$.evidence.eventId')
                FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
                AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='gap'
                ORDER BY position DESC LIMIT 1",params![tenant,a.attempt],|r|r.get::<_,String>(0))?)
            };
            source["action"] = json!(if gap { "gap" } else { "resynchronized" });
            source["reasonCode"] = json!(if gap {
                "missing_evidence"
            } else {
                "source_restored"
            });
            source["explanation"] = json!(if gap {
                "Missing source evidence blocks automatic intervention."
            } else {
                "The verifier established a new coverage boundary."
            });
            source["cause"] = json!(event);
            self.event("oversight", source)?;
        }
        for g in self.a.oversight_active(self.generation, self.now) {
            if g.run.as_ref().is_none_or(|r| r == &a.run) && g.sources.contains(&input.source) {
                self.project(g, a, input, &event)?;
            }
        }
        Ok("recorded")
    }

    fn project(&self, g: &Assignment, a: &Workload, input: &Signal, event: &str) -> Result<()> {
        let mut observation = record(
            g,
            a,
            "service/verifier",
            "observation",
            "scoped_signal",
            "The source and redacted fields match the current assignment.",
        );
        observation["cause"] = json!(event);
        observation["source"] = json!(input.source);
        observation["occurredAt"] = json!(input.occurred_at);
        observation["marker"] = json!(input.marker);
        observation["eventId"] = json!(digest(&(&g.id, g.revision, event))?);
        if let Some(id) = &input.transfer_id {
            observation["transfer"] = json!(digest(&(&a.tenant, &a.attempt, id))?);
        }
        self.event("oversight", observation)?;
        if input.source != "denials" || g.mode == "observe" {
            return Ok(());
        }
        let count:i64 = self.db.query_row("SELECT count(DISTINCT json_extract(payload,'$.evidence.transfer'))
            FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
            AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='observation'
            AND json_extract(payload,'$.evidence.assignment')=?3 AND json_extract(payload,'$.evidence.revision')=?4
            AND json_extract(payload,'$.evidence.occurredAt')>?5 AND position>coalesce((SELECT MAX(position)
                FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
                AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action') IN ('released','resynchronized')),0)",
            params![self.a.tenant,a.attempt,g.id,i64::try_from(g.revision)?,input.occurred_at.saturating_sub(60)],|r|r.get(0))?;
        let authorized =
            g.kind != "agent" && g.mode == "contain" && g.permissions.contains("pause");
        let covered = self.coverage(&a.attempt)?;
        let held = self.oversight_held(&a.attempt)?;
        let (reason, explanation) = if !covered {
            ("missing_evidence", "The required source has a gap.")
        } else if count < 3 {
            (
                "below_threshold",
                "Fewer than three distinct transfers were blocked in the preceding minute.",
            )
        } else if held {
            (
                "already_held",
                "A security hold already blocks dispatch for this attempt.",
            )
        } else if !authorized {
            (
                "advisory_only",
                "This observer has no authority to pause dispatch.",
            )
        } else {
            (
                "denial_threshold",
                "Three distinct verified transfers were blocked within sixty seconds.",
            )
        };
        let mut decision = record(g, a, "coordinator", "decision", reason, explanation);
        decision["count"] = json!(count);
        decision["windowSeconds"] = json!(60);
        decision["threshold"] = json!(3);
        decision["cause"] = json!(event);
        self.event("oversight", decision.clone())?;
        if held && count >= 3 && covered {
            decision["action"] = json!("notificationSkipped");
            decision["reasonCode"] = json!("grouped_repeat");
            decision["explanation"] = json!("This denial is part of an existing incident.");
            self.event("oversight", decision)?;
            return Ok(());
        }
        if count < 3 || held || !covered {
            return Ok(());
        }
        let episode = digest(&(
            "oversight@1",
            &a.tenant,
            &a.run,
            &a.attempt,
            a.generation,
            event,
        ))?;
        decision["episode"] = json!(episode);
        decision["route"] = json!(g.route);
        decision["notificationAuthorized"] = json!(g.permissions.contains("notify"));
        if g.permissions.contains("notify") {
            decision["bindingDigest"] = json!(
                g.binding_digest
                    .as_deref()
                    .context("missing approved notification binding")?
            );
        }
        decision["reviewBy"] = json!(
            self.now
                .saturating_add(i64::try_from(g.escalation_seconds)?)
        );
        decision["action"] = json!(if authorized { "held" } else { "advisory" });
        self.event("oversight", decision.clone())?;
        if g.permissions.contains("notify") {
            decision["action"] = json!("notify");
            decision["route"] = json!(g.route);
            decision["state"] = json!("open");
            decision["episodeRevision"] = json!(1);
            decision["reasonCode"] = json!("verified_incident");
            decision["explanation"] = json!("The assigned responder must inspect this incident.");
            self.event("oversight", decision)?;
        } else {
            decision["action"] = json!("notificationSkipped");
            decision["reasonCode"] = json!("notify_not_granted");
            decision["explanation"] = json!("The assignment does not authorize delivery.");
            self.event("oversight", decision)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
