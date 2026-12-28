//! All scope decisions are made again in the same transaction as the
//! intervention. A supervisor never supplies an actor, Pod or destination.
use super::*;
use crate::{
    domain::oversight::Assignment as Grant,
    runner::Assignment,
    store::oversight::{Signal, record},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Finding {
    action: String,
    assignment: String,
    revision: u64,
    run: String,
    event_id: String,
    reason: String,
    model_revision: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Stop {
    assignment: String,
    revision: u64,
    episode: String,
    generation: i64,
    reason: String,
}

fn refused(s: &Site<'_>, c: &Caller, what: &str, why: &str) -> Result<Reply> {
    s.event("oversight",json!({"action":"refused","by":c.subject,"requested":what,
        "reasonCode":why,"explanation":"Current evidence and assignment did not authorize the requested action."}))?;
    Ok(denied())
}

fn incident(s: &Site<'_>, id: &str) -> Result<Option<Value>> {
    let raw:Option<String>=s.db.query_row("SELECT payload FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
        AND json_extract(payload,'$.evidence.episode')=?2 AND json_extract(payload,'$.evidence.action') IN ('held','released')
        ORDER BY position DESC LIMIT 1",params![s.a.tenant,id],|r|r.get(0)).optional()?;
    let Some(raw) = raw else { return Ok(None) };
    let mut value: Value = serde_json::from_str(&raw)?;
    Ok((value["evidence"]["action"] == "held").then(|| value["evidence"].take()))
}

impl Coordinator {
    fn scoped_work(&self, s: &Site<'_>, g: &Grant, run: &str) -> Result<Option<Assignment>> {
        if g.actor != SUPPORT || g.run.as_ref().is_some_and(|r| r != run) {
            return Ok(None);
        }
        let Ok(raw) = Queue::get(s.db, &s.a.tenant, run) else {
            return Ok(None);
        };
        let a: Assignment = serde_json::from_value(raw)?;
        if self.cfg.placement.as_ref() != Some(&a.placement) || self.managed(&a, s.now).is_err() {
            return Ok(None);
        }
        let o = s.get(run)?;
        if o.intent["actor"] != g.actor
            || o.attempt != a.attempt
            || o.cancelled
            || o.generation != s.generation
            || !o.valid_review(&s.a, s.now)
            || !s.a.can_invoke(&o.subject)
        {
            return Ok(None);
        }
        Ok(Some(a))
    }

    pub(super) fn oversight_request(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: Value,
    ) -> Result<Reply> {
        if s.locked {
            return Ok(denied());
        }
        if let ("POST", ["requests", id, "decisions"], "reviewer") =
            (method, parts, c.role.as_str())
        {
            return self.release(s, c, id, body);
        }
        if self.cfg.oversight.is_none() || s.a.suspended {
            return refused(s, c, "oversight", "disabled");
        }
        if method == "POST"
            && parts == ["events"]
            && c.role == "verifier"
            && c.subject == "service/verifier"
        {
            let Ok(signal) = serde_json::from_value::<Signal>(body) else {
                return refused(s, c, "observe", "invalid_source");
            };
            let Ok(a) = Queue::ready(s.db, &c.tenant, &signal.attempt, s.now) else {
                return refused(s, c, "observe", "attempt_unready");
            };
            if !signal.matches(&a, s.now)
                || self.cfg.placement.as_ref() != Some(&a.placement)
                || self.managed(&a, s.now).is_err()
                || !s.a.oversight_active(s.generation, s.now).any(|g| {
                    g.sources.contains(&signal.source)
                        && g.run.as_ref().is_none_or(|id| id == &a.run)
                })
            {
                return refused(s, c, "observe", "unverified_signal");
            }
            let launch = s.get(&a.run)?;
            if launch.intent["actor"] != SUPPORT
                || launch.attempt != a.attempt
                || launch.cancelled
                || launch.generation != s.generation
                || !launch.valid_review(&s.a, s.now)
            {
                return refused(s, c, "observe", "launch_changed");
            }
            let outcome = s.ingest(&a, &signal)?;
            return if outcome == "conflict" {
                refused(s, c, "observe", "sequence_conflict")
            } else {
                Ok((200, json!({"status":outcome})))
            };
        }
        let Some(g) =
            s.a.oversight_for(&c.subject, s.generation, s.now)
                .filter(|g| c.role == "supervisor" && (g.kind != "human" || c.fresh))
        else {
            return refused(s, c, "oversight", "assignment_inactive");
        };
        match (method, parts) {
            ("GET", ["events"]) => self.feed(s, c, g, body["cursor"].as_i64().unwrap_or(0)),
            ("POST", ["access", "preview"]) if body == json!({"profile":"oversight"}) => Ok((
                200,
                json!({
                "assignment":g,"directPodAccess":false,"machineApproval":false,"localCpuControl":false,
                "coverage":"verified-source-only","retentionSeconds":300}),
            )),
            ("POST", ["operations"]) => {
                let Ok(request) = serde_json::from_value::<Finding>(body) else {
                    return refused(s, c, "report", "invalid_finding");
                };
                self.report(s, c, g, request)
            }
            ("POST", ["runs", id, "cancel"]) => {
                let Ok(request) = serde_json::from_value::<Stop>(body) else {
                    return refused(s, c, "cancel", "invalid_intervention");
                };
                self.intervene(s, c, g, id, request)
            }
            _ => refused(s, c, "oversight", "wrong_interface"),
        }
    }

    fn feed(&self, s: &Site<'_>, c: &Caller, g: &Grant, after: i64) -> Result<Reply> {
        if after < 0 {
            return Ok(conflict());
        }
        // This cursor is a count within one assignment revision. It never
        // exposes offsets, IDs or event counts from a different assignment.
        let mut stmt=s.db.prepare("SELECT payload FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
            AND json_extract(payload,'$.evidence.assignment')=?2 AND json_extract(payload,'$.evidence.revision')=?3
            AND json_extract(payload,'$.evidence.action')='observation' ORDER BY position LIMIT 64 OFFSET ?4")?;
        let rows = stmt.query_map(
            params![c.tenant, g.id, i64::try_from(g.revision)?, after],
            |r| r.get::<_, String>(0),
        )?;
        let mut items = vec![];
        let mut cursor = after;
        for row in rows {
            cursor = cursor.checked_add(1).context("invalid cursor")?;
            let event: Value = serde_json::from_str(&row?)?;
            let e = &event["evidence"];
            let run = e["run"].as_str().context("signal run")?;
            let Some(a) = self.scoped_work(s, g, run)? else {
                continue;
            };
            if event["at"].as_i64().is_none_or(|at| s.now >= at + 300)
                || e["podUid"] != json!(a.pod_uid)
                || e["attempt"] != a.attempt
                || e["generation"] != a.generation
                || e["grantRevision"] != json!(a.grant_revision)
                || e["source"].as_str().is_none_or(|v| !g.sources.contains(v))
            {
                continue;
            }
            let mut item = json!({"id":e["eventId"],"run":run,"generation":a.generation,"source":e["source"],"at":e["occurredAt"]});
            if g.fields.contains("marker") {
                item["marker"] = e["marker"].clone();
            }
            if g.fields.contains("reason") {
                item["reasonCode"] = e["reasonCode"].clone();
                if e["source"] == "denials" {
                    item["transferRef"] = json!(digest(&(&g.id, g.revision, &e["transfer"]))?);
                }
            }
            items.push(item);
        }
        s.event(
            "oversight",
            json!({"action":"access","by":c.subject,"assignment":g.id,"revision":g.revision,
            "from":after,"to":cursor,"returned":items.len(),"reasonCode":"scoped_read",
            "explanation":"Only current authorized evidence and fields were returned."}),
        )?;
        Ok((
            200,
            json!({"assignment":g.id,"revision":g.revision,"cursor":cursor,"items":items}),
        ))
    }

    fn report(&self, s: &Site<'_>, c: &Caller, g: &Grant, f: Finding) -> Result<Reply> {
        if f.action != "oversight.report@1"
            || f.assignment != g.id
            || g.revision != f.revision
            || !g.permissions.contains("report")
            || !matches!(
                f.reason.as_str(),
                "policy_denial" | "resource_spike" | "human_concern" | "advisory"
            )
            || (g.kind == "agent"
                && (f.model_revision.as_ref() != Some(&g.supervisor_revision)
                    || f.reason != "advisory"))
            || (g.kind != "agent" && f.model_revision.is_some())
        {
            return refused(s, c, "report", "report_not_granted");
        }
        let Some(a) = self.scoped_work(s, g, &f.run)? else {
            return refused(s, c, "report", "stale_workload");
        };
        let raw:Option<String>=s.db.query_row("SELECT payload FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
            AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='observation'
            AND json_extract(payload,'$.evidence.eventId')=?3 AND json_extract(payload,'$.evidence.assignment')=?4
            AND json_extract(payload,'$.evidence.revision')=?5",params![c.tenant,a.attempt,f.event_id,g.id,i64::try_from(g.revision)?],|r|r.get(0)).optional()?;
        let Some(raw) = raw else {
            return refused(s, c, "report", "unknown_evidence");
        };
        let event: Value = serde_json::from_str(&raw)?;
        let e = &event["evidence"];
        if event["at"].as_i64().is_none_or(|at| s.now >= at + 300)
            || e["podUid"] != json!(a.pod_uid)
            || (f.reason == "policy_denial" && e["source"] != "denials")
            || (f.reason == "resource_spike" && e["marker"] != "resourceSpike")
            || (f.reason == "human_concern" && g.kind != "human")
        {
            return refused(s, c, "report", "evidence_mismatch");
        }
        let finding = digest(&("finding@1", &g.id, g.revision, &f.event_id, &f.reason))?;
        let mut value = record(
            g,
            &a,
            &c.subject,
            "finding",
            &f.reason,
            "The supervisor cited scoped evidence. A report alone never authorizes a stop.",
        );
        value["finding"] = json!(finding);
        value["cause"] = json!(f.event_id);
        value["modelRevision"] = json!(f.model_revision);
        let active:Option<String>=s.db.query_row("SELECT json_extract(payload,'$.evidence.episode') FROM audit
            WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight' AND json_extract(payload,'$.evidence.attempt')=?2
            AND json_extract(payload,'$.evidence.action')='held' AND json_extract(payload,'$.evidence.assignment')=?3
            AND json_extract(payload,'$.evidence.revision')=?4 ORDER BY position DESC LIMIT 1",
            params![c.tenant,a.attempt,g.id,i64::try_from(g.revision)?],|r|r.get(0)).optional()?;
        let mut reply = json!({"finding":finding,"status":"advisory"});
        if let Some(id) = active
            && incident(s, &id)?.is_some()
            && s.coverage(&a.attempt)?
        {
            value["episode"] = json!(id);
            reply["episode"] = json!(id);
            reply["status"] = json!("held");
        }
        s.event("oversight", value)?;
        Ok((202, reply))
    }

    fn intervene(
        &self,
        s: &Site<'_>,
        c: &Caller,
        g: &Grant,
        run: &str,
        request: Stop,
    ) -> Result<Reply> {
        if g.mode != "contain"
            || g.kind == "agent"
            || !g.permissions.contains("cancel")
            || request.assignment != g.id
            || request.revision != g.revision
            || request.reason != "denial_threshold"
        {
            return refused(s, c, "cancel", "cancel_not_granted");
        }
        let Some(a) = self.scoped_work(s, g, run)? else {
            return refused(s, c, "cancel", "stale_or_unrelated_run");
        };
        let Some(mut hold) = incident(s, &request.episode)? else {
            return refused(s, c, "cancel", "no_active_hold");
        };
        if hold["assignment"] != g.id
            || hold["revision"] != g.revision
            || hold["attempt"] != a.attempt
            || hold["podUid"] != json!(a.pod_uid)
            || hold["grantRevision"] != json!(a.grant_revision)
            || request.generation != a.generation
            || hold["generation"] != a.generation
            || !s.coverage(&a.attempt)?
        {
            return refused(s, c, "cancel", "binding_changed");
        }
        let unresolved: i64 = s.db.query_row(
            "SELECT count(*) FROM operations WHERE tenant=?1 AND attempt=?2
            AND state IN ('unknown','billing_pending','reserved')",
            params![c.tenant, a.attempt],
            |r| r.get(0),
        )?;
        hold["action"] = json!("cancelRequested");
        hold["by"] = json!(c.subject);
        hold["unresolved"] = json!(unresolved);
        hold["explanation"] = json!(
            "The supervisor requested cancellation of the held attempt. Issued effects retain their reservations."
        );
        s.event("oversight", hold.clone())?;
        let mut op = s.get(run)?;
        s.cancel(&mut op)?;
        let stop = Queue::cancel(s.db, &s.a.tenant, run)?;
        ensure!(stop["phase"] == "stopping", "invalid cancellation");
        hold["action"] = json!("cancelApplied");
        hold["reasonCode"] = json!("cancel_authorized");
        hold["explanation"] =
            json!("New dispatches are blocked. The runner must still confirm destruction.");
        s.event("oversight", hold)?;
        Ok((
            202,
            json!({"episode":request.episode,"status":"stopping","verified":false}),
        ))
    }

    fn release(&self, s: &Site<'_>, c: &Caller, id: &str, body: Value) -> Result<Reply> {
        let Some(mut h) = incident(s, id)? else {
            return refused(s, c, "release", "no_active_hold");
        };
        let run = h["run"].as_str().context("hold run")?;
        let o = s.get(run)?;
        let mut ok = c.fresh
            && o.reviewable(&s.a, &c.subject)
            && c.subject != h["owner"]
            && c.subject != h["supervisor"]
            && body["revision"] == h["revision"]
            && body["digest"] == digest(&h)?
            && body.as_object().is_some_and(|v| v.len() == 4)
            && h["attempt"] == o.attempt;
        let a: Assignment = serde_json::from_value(Queue::get(s.db, &c.tenant, run)?)?;
        ok &= h["podUid"] == json!(a.pod_uid)
            && h["generation"] == a.generation
            && a.attempt == o.attempt;
        let reason = match body["reason"].as_str() {
            Some("false_positive")
                if !o.cancelled && self.managed(&a, s.now).is_ok() && s.coverage(&a.attempt)? =>
            {
                "A reviewer verified a false positive against a current workload."
            }
            Some("verified_cleanup") if a.phase == crate::runner::Phase::Cleaned => {
                "A reviewer confirmed that the runner verified cleanup. Any replacement requires a fresh attempt."
            }
            _ => return refused(s, c, "release", "missing_correction"),
        };
        if !ok {
            return refused(s, c, "release", "independent_review_required");
        }
        let overdue = h["reviewBy"].as_i64().is_some_and(|t| s.now >= t);
        if overdue {
            s.review_alert(h.clone(), true)?;
        }
        h["action"] = json!("released");
        h["reasonCode"] = body["reason"].clone();
        h["by"] = json!(c.subject);
        h["explanation"] = json!(reason);
        s.event("oversight", h.clone())?;
        if h["notificationAuthorized"] != true {
            return Ok((
                200,
                json!({"episode":id,"status":"resolved","resumed":false}),
            ));
        }
        h["action"] = json!("notify");
        h["state"] = json!("resolved");
        h["episodeRevision"] = json!(2);
        s.event("oversight", h)?;
        Ok((
            200,
            json!({"episode":id,"status":"resolved","resumed":false}),
        ))
    }
}

pub(super) fn inbox(s: &Site<'_>, c: &Caller) -> Result<Vec<Value>> {
    let mut items = vec![];
    if !c.fresh || !matches!(c.role.as_str(), "reviewer" | "owner") {
        return Ok(items);
    }
    s.escalate_oversight()?;
    let mut stmt=s.db.prepare("SELECT payload FROM audit h WHERE h.tenant=?1 AND json_extract(h.payload,'$.kind')='oversight'
        AND json_extract(h.payload,'$.evidence.action')='held'
        AND NOT EXISTS(SELECT 1 FROM audit r WHERE r.tenant=h.tenant AND json_extract(r.payload,'$.kind')='oversight'
         AND json_extract(r.payload,'$.evidence.attempt')=json_extract(h.payload,'$.evidence.attempt')
         AND json_extract(r.payload,'$.evidence.action')='released' AND r.position>h.position)
        ORDER BY position DESC LIMIT 64")?;
    for row in stmt.query_map([&s.a.tenant], |r| r.get::<_, String>(0))? {
        let event: Value = serde_json::from_str(&row?)?;
        let h = &event["evidence"];
        let run = h["run"].as_str().context("missing incident run")?;
        let o = s.get(run)?;
        if !((c.role == "owner" && s.a.owners.get(SUPPORT) == Some(&c.subject))
            || (c.role == "reviewer" && o.reviewable(&s.a, &c.subject)))
        {
            continue;
        }
        let phase = Queue::get(s.db, &c.tenant, run)?;
        let unsettled: i64 = s.db.query_row(
            "SELECT count(*) FROM operations WHERE tenant=?1 AND attempt=?2
            AND state IN ('unknown','billing_pending','reserved')",
            params![c.tenant, o.attempt],
            |r| r.get(0),
        )?;
        items.push(json!({"episode":h["episode"],"run":run,"revision":h["revision"],"digest":digest(h)?,
            "decision":"held","reasonCode":h["reasonCode"],"explanation":h["explanation"],"count":h["count"],
            "reviewBy":h["reviewBy"],"overdue":h["reviewBy"].as_i64().is_some_and(|t|s.now>=t),"workload":phase["phase"],"unresolved":unsettled,
            "stopVerified":phase["phase"]=="cleaned" && phase["podUid"]==h["podUid"]}));
    }
    Ok(items)
}

pub(super) fn cleaned(s: &Site<'_>, observation: &Value) -> Result<()> {
    let attempt = observation["attempt"].as_str().context("attempt")?;
    if observation["phase"] != "cleaned" || !s.oversight_held(attempt)? {
        return Ok(());
    }
    let raw:String=s.db.query_row("SELECT payload FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='oversight'
        AND json_extract(payload,'$.evidence.attempt')=?2 AND json_extract(payload,'$.evidence.action')='held'
        ORDER BY position DESC LIMIT 1",params![s.a.tenant,attempt],|r|r.get(0))?;
    let mut h = serde_json::from_str::<Value>(&raw)?["evidence"].take();
    ensure!(
        observation["podUid"].is_string()
            && h["podUid"] == observation["podUid"]
            && h["generation"] == observation["generation"],
        "mismatched destruction"
    );
    h["action"] = json!("stopVerified");
    h["by"] = json!("service/verifier");
    h["reasonCode"] = json!("destruction_verified");
    h["explanation"] = json!(
        "Independent signed evidence confirmed stop and workspace removal for the original Pod UID."
    );
    s.event("oversight", h)
}
