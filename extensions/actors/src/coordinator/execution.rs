use super::*;
use crate::{runner::gateway, store::Gate};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Run {
    request_key: String,
    actor: String,
    actor_version: u64,
    profile: String,
    deadline: i64,
    proposal: Proposal,
}
impl Run {
    pub(super) fn launch(
        &self,
        tenant: &str,
        subject: &str,
        now: i64,
    ) -> Result<Option<(String, String, Proposal)>> {
        if self.actor != SUPPORT
            || self.actor_version != 1
            || self.profile != "trusted"
            || self.deadline <= now
            || self.deadline > now + 3600
            || self.request_key.is_empty()
            || self.request_key.len() > 128
            || self.proposal.action == "inventory.lookup@1"
        {
            return Ok(None);
        }
        self.proposal.validate().context("invalid_input")?;
        let run_id = digest(&(tenant, subject, "runs", &self.request_key))?;
        let attempt = format!("a-{}", &run_id[..32]);
        let mut launch = self.proposal.clone();
        // Launch and the connector's later effect must never reuse
        // one approval or collide in the logical method key space.
        launch.request_key = digest(&("launch", &run_id))?;
        Ok(Some((run_id, attempt, launch)))
    }
}
impl Coordinator {
    pub(super) fn activate(&self, s: &Site<'_>, o: &Operation) -> Result<()> {
        let run = &o.intent["run"];
        let placement = self.cfg.placement.as_ref().context("no execution")?;
        ensure!(
            run["placement"] == json!(placement)
                && o.valid_review(&s.a, s.now)
                && !s.locked
                && !s.a.suspended
                && s.generation == o.generation,
            "assignment denied"
        );
        Queue::enqueue(s.db, &s.a.tenant, run.clone(), s.now)?;
        s.event(
            "assignment",
            json!({"run":o.id,"attempt":o.attempt,"digest":o.digest}),
        )
    }
    pub(super) fn gateway_keys(&self) -> Result<Value> {
        let keys = std::fs::read(
            self.cfg
                .gateway_keys
                .as_ref()
                .context("missing gateway configuration")?,
        )?;
        ensure!(keys.len() <= 65536, "oversized JWKS");
        Ok(api::parse_object(&keys)?)
    }
    pub(super) fn execution(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        mut body: Value,
    ) -> Result<Reply> {
        let Some(placement) = &self.cfg.placement else {
            return Ok(refuse(403, "management_only"));
        };
        let tenant = &c.tenant;
        match (method, parts, c.role.as_str()) {
            ("POST", ["runs"], "requester") => {
                let req: Run = parse(body)?;
                let Some((run_id, attempt, launch)) = req.launch(tenant, &c.subject, s.now)? else {
                    return Ok(denied());
                };
                let mut o = s.propose(&run_id, &c.subject, launch, &attempt)?;
                let assignment = json!({"run":run_id,"attempt":attempt,"generation":1,"deadline":req.deadline,"placement":placement});
                if let Some(old) = o.intent.get("run") {
                    if old != &assignment || o.intent["approvedInput"] != json!(req.proposal) {
                        return Ok(conflict());
                    }
                } else {
                    o.intent["run"] = assignment;
                    o.intent["approvedInput"] = json!(req.proposal);
                    o.digest = digest(&o.intent)?;
                    s.save(&o, "launchRequested")?;
                }
                let (status, mut view) = result(&o, true);
                view["runId"] = json!(run_id);
                Ok((status, view))
            }
            ("GET", ["runs", id], "requester") => {
                let o = s.get(id)?;
                if o.subject != c.subject || o.intent.get("run").is_none() {
                    return Ok(denied());
                }
                let mut view = o.preview();
                if o.vote.is_some() {
                    view["assignment"] = Queue::get(s.db, tenant, id)?;
                }
                Ok((200, view))
            }
            ("POST", ["attempts", attempt, "readiness"], "gateway") => {
                if s.locked || s.a.suspended || body.as_object().is_none_or(|v| v.len() != 1) {
                    return Ok(denied());
                }
                let Some(projection) = body["projection"].as_str() else {
                    return Ok(denied());
                };
                match gateway::readiness(
                    s.db,
                    tenant,
                    attempt,
                    projection,
                    &self.gateway_keys()?,
                    s.now,
                ) {
                    Ok(Some(assignment)) if assignment.placement == *placement => {
                        Ok((200, json!(assignment)))
                    }
                    Ok(None) => Ok(refuse(503, "unready")),
                    _ => Ok(denied()),
                }
            }
            ("GET", ["assignments"], "runner") => {
                let items = Queue::assignments(s.db, tenant, s.now)?;
                for a in items["items"].as_array().context("assignments")? {
                    let run = a["run"].as_str().context("run")?;
                    let o = s.get(run)?;
                    if s.locked
                        || s.a.suspended
                        || s.generation != o.generation
                        || a["placement"] != json!(placement)
                        || o.cancelled
                        || !o.valid_review(&s.a, s.now)
                    {
                        Queue::cancel(s.db, tenant, run)?;
                    }
                }
                Ok((200, Queue::assignments(s.db, tenant, s.now)?))
            }
            ("POST", ["attempts", attempt, "observations"], "runner") => {
                let observation = Queue::observe(s.db, tenant, attempt, body, s.now)?;
                s.event("observed",json!({"attempt":attempt,"phase":observation["phase"],"pod":observation["podUid"]}))?;
                Ok((200, observation))
            }
            ("POST", ["operations", id, "receipts"], "connector") => {
                let mut o = s.get(id)?;
                if !s.receipt(&mut o, &body)? {
                    return Ok(denied());
                }
                Ok((200, o.status()))
            }
            ("POST", ["operations", id, "close"], "recovery") => {
                let o = s.get(id)?;
                if body["revision"] != o.revision || body.as_object().is_none_or(|m| m.len() != 1) {
                    return Ok(conflict());
                }
                if s.balance(id)?["claims"] != 1 {
                    return Ok(denied());
                }
                if matches!(o.status.as_str(), "unknown" | "billing_pending") {
                    s.event(
                        "closeRequested",
                        json!({"operation":id,"subject":c.subject}),
                    )?;
                    Ok((200, json!({"order":o.order()})))
                } else {
                    Ok(result(&o, false))
                }
            }
            ("POST", ["operations"] | ["operations", _, "claim"], "connector") => {
                if s.locked || s.a.suspended {
                    return Ok(denied());
                }
                let Some(assertion) = body.as_object_mut().and_then(|b| b.remove("assertion"))
                else {
                    return Ok(denied());
                };
                let Some(assertion) = assertion.as_str() else {
                    return Ok(denied());
                };
                let keys = self.gateway_keys()?;
                let Ok(assignment) =
                    gateway::verify(s.db, tenant, assertion, &keys, method, &body, s.now)
                else {
                    return Ok(denied());
                };
                if &assignment.placement != placement || body["attempt"] != assignment.attempt {
                    return Ok(denied());
                }
                let launch = s.get(&assignment.run)?;
                if !launch.valid_review(&s.a, s.now)
                    || launch.cancelled
                    || launch.generation != s.generation
                    || launch.intent["approvedInput"] != body["proposal"]
                    || launch.attempt != assignment.attempt
                {
                    return Ok(denied());
                }
                let p: Proposal = parse(body["proposal"].clone())?;
                if parts.len() == 1 {
                    if body.as_object().is_none_or(|b| b.len() != 2) {
                        return Ok(denied());
                    }
                    let o = s.propose(&id()?, &launch.subject, p, &launch.attempt)?;
                    return Ok(result(&o, false));
                }
                let id = parts[1];
                if body["operationId"] != id || body.as_object().is_none_or(|b| b.len() != 3) {
                    return Ok(conflict());
                }
                let mut o = s.get(id)?;
                if o.subject != launch.subject
                    || o.attempt != launch.attempt
                    || o.proposal != p
                    || o.intent.get("run").is_some()
                {
                    return Ok(conflict());
                }
                if s.claim(&mut o, &p, &launch.attempt, Gate::Immediate)? {
                    Ok((
                        200,
                        json!({"issued":true,"order":o.order(),"operationId":id,"digest":o.digest}),
                    ))
                } else {
                    Ok(result(&o, false))
                }
            }
            _ => Ok(denied()),
        }
    }
}
