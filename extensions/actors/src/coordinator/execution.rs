use super::*;
use crate::runner::gateway;
#[cfg(test)]
use crate::store::Gate;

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
/// Only a verified active assignment reaches this point. Keep reads
/// outside the dispatch ledger, even on replay of an existing proposal.
pub(super) fn stock(
    s: &Site<'_>,
    launch: &Operation,
    mut op: Operation,
    review: Option<(&stock_review::Config, &crate::runner::Assignment)>,
) -> Result<Reply> {
    if s.locked
        || s.oversight_held(&launch.attempt)?
        || s.a.suspended
        || !launch.valid_review(&s.a, s.now)
        || launch.cancelled
        || launch.generation != s.generation
        || launch.intent["approvedInput"] != json!(op.proposal)
        || launch.attempt != op.attempt
        || launch.subject != op.subject
        || op.proposal.action != "inventory.lookup@1"
        || op.cancelled
        || op.generation != s.generation
        || s.now >= op.expiry
        || !matches!(op.status.as_str(), "pending" | "read_authorized")
        || op.intent["authority"] != s.a.basis(op.proposal.mode())
        || op.intent["account"] != s.a.account
        || digest(&op.intent)? != op.digest
    {
        return Ok(denied());
    }
    let mut sources = s.sources(&launch.attempt)?;
    sources.insert("catalog".into());
    let evidence =
        s.a.evaluate(&op.proposal, &op.subject, &sources, &op.attempt, s.now);
    if !evidence.active || evidence.result["decision"] != "allow" {
        return Ok(if evidence.result["decision"] == "unavailable" {
            refuse(503, "unavailable")
        } else {
            denied()
        });
    }
    match review {
        Some((config, a)) if !config.authorize(s, a, launch, &op)? => return Ok(denied()),
        None if launch.intent.get("stockReview").is_some() => return Ok(denied()),
        _ => {}
    }
    s.read(&launch.attempt, "catalog", SUPPORT)?;
    op.status = "read_authorized".into();
    op.evidence = evidence;
    s.save(&op, "stockRead")?;
    Ok((
        200,
        json!({"operationId":op.id,"digest":op.digest,"status":op.status,"lookup":op.order()}),
    ))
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
        self.cfg
            .verification_keys()?
            .0
            .context("no network gateway configured")
    }
    // The runner cannot assert its own permissions. Reload the independent
    // verifier's grant on every readiness check, observation, read and claim.
    pub(super) fn managed(&self, a: &crate::runner::Assignment, now: i64) -> Result<()> {
        let (_, verifier) = self.cfg.verification_keys()?;
        let evidence = self.cfg.proofs()?;
        let proof = evidence[&a.attempt]["management"]
            .as_str()
            .context("missing grant")?;
        crate::runner::verify_management(a, proof, &verifier, now)
    }
    pub(super) fn execution(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        mut body: Value,
        handoff: Option<gateway::Handoff<'_>>,
    ) -> Result<Reply> {
        let Some(placement) = &self.cfg.placement else {
            return Ok(refuse(403, "management_only"));
        };
        let tenant = &c.tenant;
        match (method, parts, c.role.as_str()) {
            ("POST", ["runs"], "requester") => {
                if self.review_config().is_some() {
                    return Ok(denied());
                }
                let req: Run = parse(body)?;
                let Some((run_id, attempt, launch)) = req.launch(tenant, &c.subject, s.now)? else {
                    return Ok(denied());
                };
                let terms = if req.proposal.action == "inventory.lookup@1" {
                    match &self.cfg.stock_review {
                        Some(config) if !config.eligible(&req.proposal) => return Ok(denied()),
                        Some(config) => Some(config.report()),
                        None => None,
                    }
                } else {
                    None
                };
                let mut o = s.propose(&run_id, &c.subject, launch, &attempt)?;
                let assignment = json!({"run":run_id,"attempt":attempt,"generation":1,"deadline":req.deadline,"placement":placement});
                if let Some(old) = o.intent.get("run") {
                    if old != &assignment
                        || o.intent["approvedInput"] != json!(req.proposal)
                        || o.intent.get("stockReview") != terms.as_ref()
                    {
                        return Ok(conflict());
                    }
                } else {
                    o.intent["run"] = assignment;
                    o.intent["approvedInput"] = json!(req.proposal);
                    if let Some(terms) = terms {
                        o.intent["stockReview"] = terms;
                    }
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
                    let a = Queue::get(s.db, tenant, id)?;
                    // A status read is not authority to list a Pod, including
                    // one that the cluster administrator just took back.
                    view["assignment"] = json!({"phase":a["phase"],"attempt":a["attempt"],
                        "outcome":a["outcome"],"deadline":a["deadline"],"generation":a["generation"]});
                }
                Ok((200, view))
            }
            ("POST", ["attempts", attempt, "readiness"], "gateway") => {
                let tool_scope = matches!(
                    body["toolScope"].as_str(),
                    Some("2025-06-18" | "2026-07-28")
                );
                if s.locked || s.a.suspended {
                    return Ok(denied());
                }
                let Some(fields) = body.as_object() else {
                    return Ok(denied());
                };
                let worker = body.get("worker");
                let ready = match handoff {
                    Some(gateway::Handoff::Readiness(p))
                        if fields.len() == usize::from(tool_scope)
                            || (fields.len()
                                == 1 + usize::from(fields.contains_key("completion"))
                                && worker.is_some()) =>
                    {
                        p.ready(s.db, tenant, attempt, s.now)
                    }
                    None if self.cfg.execution.is_none()
                        && fields.len() == 1 + usize::from(tool_scope) =>
                    {
                        let Some(projection) = body["projection"].as_str() else {
                            return Ok(denied());
                        };
                        gateway::readiness(
                            s.db,
                            tenant,
                            attempt,
                            projection,
                            &self.gateway_keys()?,
                            s.now,
                        )
                    }
                    _ => return Ok(denied()),
                };
                match ready {
                    Ok(Some(assignment)) if assignment.placement == *placement => {
                        if s.oversight_held(&assignment.attempt)? {
                            return Ok(refuse(403, "security_hold"));
                        }
                        if self.managed(&assignment, s.now).is_err() {
                            Queue::cancel(s.db, tenant, &assignment.run)?;
                            return Ok(refuse(503, "unverified_management"));
                        }
                        if assignment.run.starts_with("review-") {
                            let Some(request) = worker else {
                                return Ok(denied());
                            };
                            return self.review_worker(
                                s,
                                &assignment,
                                request,
                                body.get("completion"),
                            );
                        }
                        if tool_scope || worker.is_some() {
                            let launch = s.get(&assignment.run)?;
                            let input = &launch.intent["approvedInput"];
                            if !launch.valid_review(&s.a, s.now)
                                || launch.cancelled
                                || launch.generation != s.generation
                                || launch.attempt != assignment.attempt
                                || !s.a.can_invoke(&launch.subject)
                                || digest(&launch.intent)? != launch.digest
                            {
                                return Ok(denied());
                            }
                            if let Some(request) = worker {
                                if request != &json!({"kind":"ready","harness":"inventory@1"}) {
                                    return Ok(denied());
                                }
                                let input: Proposal = parse(input.clone())?;
                                input.validate()?;
                                return Ok((
                                    200,
                                    json!({"ready":true,"plan":{
                                        "harness":"inventory@1","attempt":assignment.attempt,
                                        "run":assignment.run,"generation":assignment.generation,
                                        "deadline":assignment.deadline,"input":input
                                    }}),
                                ));
                            }
                            return Ok((
                                200,
                                json!({"assignment":assignment,"action":input["action"],"proposalDigest":digest(input)?}),
                            ));
                        }
                        Ok((200, json!(assignment)))
                    }
                    Ok(None) => Ok(refuse(503, "unready")),
                    _ => Ok(denied()),
                }
            }
            ("GET", ["assignments"], "verifier") if c.subject == "service/verifier" => {
                if s.locked {
                    return Ok(denied());
                }
                Ok((200, Queue::snapshot(s.db, tenant)?))
            }
            ("GET", ["assignments"], "runner") => {
                let items = Queue::assignments(s.db, tenant, s.now)?;
                // At most one bounded feed read per poll. A missing or stale
                // feed cannot prevent a different attempt's cancellation.
                let feed = std::cell::OnceCell::new();
                for a in items["items"].as_array().context("assignments")? {
                    let run = a["run"].as_str().context("run")?;
                    let withdrawn = if run.starts_with("review-") {
                        !self.review_active(s, placement, run)?
                    } else {
                        let o = s.get(run)?;
                        s.locked
                            || s.a.suspended
                            || s.generation != o.generation
                            || a["placement"] != json!(placement)
                            || o.cancelled
                            || !o.valid_review(&s.a, s.now)
                    };
                    if withdrawn {
                        Queue::cancel(s.db, tenant, run)?;
                    }
                    if a["phase"] == "stopping"
                        && (a["podUid"].is_null() || (!withdrawn && a["outcome"] == "fenced"))
                        && a["activationWithheld"] != true
                        && a["placement"] == json!(placement)
                        && let Some(attempt) = a["attempt"].as_str()
                        && let Some((keys, proofs)) = feed.get_or_init(|| {
                            Some((
                                self.cfg.verification_keys().ok()?.1,
                                self.cfg.proofs().ok()?,
                            ))
                        })
                        && let Some(proof) = proofs[attempt]["management"].as_str()
                    {
                        let (event, result) = if a["podUid"].is_null() {
                            (
                                "cleanupPodBound",
                                Queue::bind_stopping(s.db, tenant, attempt, proof, keys, s.now)?,
                            )
                        } else {
                            (
                                "terminalAfterFence",
                                Queue::reconcile_exit(s.db, tenant, attempt, proof, keys, s.now)?,
                            )
                        };
                        if let Some(bound) = result {
                            s.event(
                                event,
                                json!({"attempt":attempt,"pod":bound.pod_uid,
                                "previousOutcome":a["outcome"],"outcome":bound.outcome,
                                "grantRevision":bound.grant_revision,"revision":bound.revision}),
                            )?;
                        }
                    }
                }
                Ok((200, Queue::assignments(s.db, tenant, s.now)?))
            }
            ("POST", ["attempts", attempt, "observations"], "runner") => {
                if body["event"]["type"] == "cleaned"
                    && Queue::verify_cleanup(s.db, tenant, attempt, s.now, || {
                        Ok((self.cfg.verification_keys()?.1, self.cfg.proofs()?))
                    })
                    .is_err()
                {
                    return Ok(refuse(503, "unverified_cleanup"));
                }
                if body["event"]["type"] == "exited" {
                    let (_, keys) = self.cfg.verification_keys()?;
                    let proofs = self.cfg.proofs()?;
                    let proof = proofs[attempt]["management"]
                        .as_str()
                        .context("missing exit proof")?;
                    Queue::verify_exit(
                        s.db,
                        tenant,
                        attempt,
                        proof,
                        &keys,
                        s.now,
                        body["event"]["success"]
                            .as_bool()
                            .context("missing exit outcome")?,
                    )?;
                }
                let observation = Queue::observe(s.db, tenant, attempt, body, s.now)?;
                if observation["phase"] == "ready" {
                    let a = Queue::ready(s.db, tenant, attempt, s.now)?;
                    self.managed(&a, s.now).context("unverified management")?;
                }
                s.event("observed",json!({"attempt":attempt,"phase":observation["phase"],"outcome":observation["outcome"],"revision":observation["revision"],"pod":observation["podUid"],"grantRevision":observation["grantRevision"]}))?;
                oversight::cleaned(s, &observation)?;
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
                let bound = match handoff {
                    Some(gateway::Handoff::Operation(binding)) => {
                        binding.consume(s.db, tenant, method, &body, s.now)
                    }
                    None if self.cfg.execution.is_none() => {
                        let Some(Value::String(assertion)) =
                            body.as_object_mut().and_then(|b| b.remove("assertion"))
                        else {
                            return Ok(denied());
                        };
                        gateway::verify(
                            s.db,
                            tenant,
                            &assertion,
                            &self.gateway_keys()?,
                            method,
                            &body,
                            s.now,
                        )
                    }
                    _ => return Ok(denied()),
                };
                let Ok(assignment) = bound else {
                    return Ok(denied());
                };
                if &assignment.placement != placement
                    || body["attempt"] != assignment.attempt
                    || s.oversight_held(&assignment.attempt)?
                {
                    return Ok(denied());
                }
                if self.managed(&assignment, s.now).is_err() {
                    Queue::cancel(s.db, tenant, &assignment.run)?;
                    return Ok(refuse(503, "unverified_management"));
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
                    if o.proposal.action == "inventory.lookup@1" {
                        return stock(
                            s,
                            &launch,
                            o,
                            self.cfg
                                .stock_review
                                .as_ref()
                                .map(|review| (review, &assignment)),
                        );
                    }
                    if let Some(key) = &self.cfg.audit_key {
                        return audit::prepare(s, key, o);
                    }
                    return Ok(result(&o, false));
                }
                if p.action == "inventory.lookup@1" {
                    return Ok(denied());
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
                if audit::issue(s, self.cfg.audit_key.as_ref(), &mut o, &p, &launch.attempt)? {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_requires_the_reviewed_read_and_live_scope_without_a_write_claim() -> Result<()> {
        let f = &verify_cases(CASES)?["fixture"];
        let a = Authority::fixture(f, Engine::Cel)?;
        let mut p = crate::rehearsal::proposal(f)?;
        p.action = "inventory.lookup@1".into();
        let run = Run {
            request_key: "rq".into(),
            actor: SUPPORT.into(),
            actor_version: 1,
            profile: "trusted".into(),
            deadline: 100,
            proposal: p.clone(),
        };
        let (id, attempt, launch) = run
            .launch(&a.tenant, "user/ana", 1)?
            .context("lookup launch")?;
        let mut db = Journal::open(Path::new(":memory:"))?;
        db.enroll(&a)?;
        db.write(&a.tenant, 1, |s| {
            let mut start = s.propose(&id, "user/ana", launch, &attempt)?;
            start.intent["approvedInput"] = json!(p);
            start.digest = digest(&start.intent)?;
            let digest = start.digest.clone();
            assert!(s.decide(&mut start, "user/lee", 1, &digest, "approve", true)?);
            let op = s.propose("lookup", "user/ana", p.clone(), &attempt)?;
            let mut changed = op.clone();
            changed.proposal.action = "inventory.reserve@1".into();
            assert_eq!(stock(s, &start, changed, None)?.0, 403);
            assert!(s.sources(&attempt)?.is_empty());
            let (code, read) = stock(s, &start, op, None)?;
            assert_eq!(code, 200);
            assert_eq!(read["status"], "read_authorized");
            assert_eq!(read["lookup"]["operationId"], "lookup");
            assert!(s.sources(&attempt)?.contains("catalog"));
            Ok(())
        })?;
        db.write(&a.tenant, 2, |s| {
            let start = s.get(&id)?;
            s.a.permit_warehouse(STOCK, "West", false, 28);
            assert_eq!(stock(s, &start, s.get("lookup")?, None)?.0, 403);
            let mut op = s.get("lookup")?;
            assert!(!s.claim(&mut op, &p, &attempt, Gate::Immediate)?);
            let balance = s.balance("lookup")?;
            for dim in [
                "heldMicros",
                "spentMicros",
                "heldUnits",
                "settledUnits",
                "claims",
            ] {
                assert_eq!(balance[dim], 0);
            }
            Ok(())
        })
    }
}
