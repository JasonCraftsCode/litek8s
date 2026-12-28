//! Check the links inside the signed events independently of the live
//! coordinator. Events can attest only the specific workload they identify.
use super::*;

fn same(a: &Value, b: &Value, fields: &[&str]) -> bool {
    fields.iter().all(|k| !a[k].is_null() && a[k] == b[k])
}
fn workload(a: &Value, b: &Value) -> bool {
    same(
        a,
        b,
        &[
            "actor",
            "run",
            "attempt",
            "generation",
            "podUid",
            "grantRevision",
        ],
    )
}
fn scoped(a: &Value, b: &Value) -> bool {
    workload(a, b)
        && same(
            a,
            b,
            &[
                "assignment",
                "revision",
                "supervisor",
                "owner",
                "rule",
                "purpose",
            ],
        )
}
fn refused(reason: &str) -> bool {
    matches!(
        reason,
        "disabled"
            | "invalid_source"
            | "attempt_unready"
            | "unverified_signal"
            | "launch_changed"
            | "sequence_conflict"
            | "assignment_inactive"
            | "invalid_finding"
            | "invalid_intervention"
            | "wrong_interface"
            | "report_not_granted"
            | "stale_workload"
            | "unknown_evidence"
            | "evidence_mismatch"
            | "cancel_not_granted"
            | "stale_or_unrelated_run"
            | "no_active_hold"
            | "binding_changed"
            | "missing_correction"
            | "independent_review_required"
    )
}

impl<'a> Replay<'a> {
    fn active_hold(&self, attempt: &str) -> bool {
        self.holds
            .values()
            .any(|h| h["active"] == true && h["attempt"] == attempt)
    }
    fn source(&mut self, e: &'a Value, at: i64) -> Result<()> {
        ensure!(
            e["by"] == "service/verifier"
                && e["actor"] == SUPPORT
                && e["reasonCode"] == "identity_verified"
                && matches!(
                    e["source"].as_str(),
                    Some("logs" | "monitoring" | "denials")
                )
                && number(e, "generation")? > 0
                && number(e, "grantRevision")? > 0,
            "invalid signal producer"
        );
        token(e, "podUid")?;
        token(e, "run")?;
        hash(e, "signalDigest")?;
        let event = hash(e, "eventId")?;
        let attempt = token(e, "attempt")?;
        let occurred = number(e, "occurredAt")?;
        let sequence = number(e, "sequence")?;
        let (last, previous) = self
            .sequences
            .insert(attempt, (sequence, occurred))
            .unwrap_or_default();
        ensure!(
            (at.saturating_sub(30)..=at).contains(&occurred)
                && occurred >= previous
                && sequence > last
                && self.sources.insert(event, e).is_none(),
            "stale or duplicate source"
        );
        if sequence != last + 1 && !self.coverage.contains_key(attempt) {
            self.awaiting_gap = Some(event)
        }
        Ok(())
    }

    pub(super) fn signal(
        &mut self,
        tenant: &str,
        e: &'a Value,
        action: &str,
        reason: &str,
        at: i64,
        row: &mut Value,
    ) -> Result<&'static str> {
        // No free-form log text, credentials, headers or provider bodies are
        // part of this schema. Even the archived explanation is never echoed.
        ensure!(
            e.as_object().is_some_and(|obj| obj.keys().all(|k| matches!(
                k.as_str(),
                "action"
                    | "by"
                    | "actor"
                    | "supervisor"
                    | "owner"
                    | "run"
                    | "attempt"
                    | "generation"
                    | "podUid"
                    | "grantRevision"
                    | "reasonCode"
                    | "explanation"
                    | "source"
                    | "eventId"
                    | "signalDigest"
                    | "sequence"
                    | "occurredAt"
                    | "cause"
                    | "assignment"
                    | "revision"
                    | "rule"
                    | "purpose"
                    | "marker"
                    | "transfer"
                    | "count"
                    | "windowSeconds"
                    | "threshold"
                    | "episode"
                    | "route"
                    | "notificationAuthorized"
                    | "bindingDigest"
                    | "reviewBy"
                    | "state"
                    | "episodeRevision"
                    | "healthEpisode"
                    | "requested"
                    | "from"
                    | "to"
                    | "returned"
                    | "operation"
                    | "modelRevision"
                    | "finding"
                    | "unresolved"
            ))),
            "unsupported oversight field"
        );
        let who = token(e, "by")?;
        match action {
            "expired" => {
                let id = hash(e, "assignment")?;
                let grant = self.grants.remove(id).context("expiry without a grant")?;
                ensure!(
                    who == "coordinator"
                        && reason == "assignment_expired"
                        && at >= grant.expires_at
                        && e["supervisor"] == grant.supervisor
                        && e["revision"] == grant.revision,
                    "invalid expiry"
                );
                return Ok(
                    "Monitoring access expired. Independent review of outstanding holds is still required.",
                );
            }
            "refused" if refused(reason) => {
                ensure!(
                    matches!(
                        token(e, "requested")?,
                        "report" | "cancel" | "release" | "observe" | "oversight"
                    ),
                    "unknown oversight action"
                );
                return Ok("The coordinator refused the requested oversight action.");
            }
            "source" => {
                self.source(e, at)?;
                return Ok("The verifier recorded a signal bound to one workload.");
            }
            "dispatchRefused" if reason == "security_hold" => {
                ensure!(
                    who == "coordinator" && self.active_hold(token(e, "attempt")?),
                    "dispatch refusal without hold"
                );
                return Ok("An active hold blocked dispatch before issue.");
            }
            "gap" | "resynchronized" => {
                let cause = hash(e, "cause")?;
                let original = self.sources.get(cause).context("gap without source")?;
                ensure!(
                    who == "service/verifier"
                        && workload(e, original)
                        && same(
                            e,
                            original,
                            &[
                                "sequence",
                                "eventId",
                                "source",
                                "occurredAt",
                                "signalDigest"
                            ]
                        )
                        && self.awaiting_gap.is_none_or(|id| id == cause),
                    "wrong coverage link"
                );
                let attempt = token(e, "attempt")?;
                if action == "gap" {
                    ensure!(
                        reason == "missing_evidence"
                            && e["healthEpisode"] == cause
                            && !self.coverage.contains_key(attempt),
                        "wrong coverage gap"
                    );
                    self.awaiting_gap = None;
                    self.coverage.insert(attempt, self.gaps.len());
                    self.gaps.push(json!({"attempt":attempt,"healthEpisode":cause,"since":at,"position":row["position"],"reasonCode":reason,"resynchronized":false}));
                    return Ok("Missing required evidence blocks automatic containment.");
                }
                ensure!(
                    reason == "source_restored" && self.awaiting_gap.is_none(),
                    "undisclosed coverage gap"
                );
                let index = self
                    .coverage
                    .remove(attempt)
                    .context("restoration without a gap")?;
                ensure!(
                    self.gaps[index]["healthEpisode"] == e["healthEpisode"],
                    "restoration of another gap"
                );
                self.gaps[index]["resynchronized"] = json!(true);
                self.gaps[index]["resynchronizedAt"] = json!(at);
                self.windows.retain(|(_, _, a), _| *a != attempt);
                return Ok(
                    "The verifier established a new coverage boundary. Earlier gaps remain historical.",
                );
            }
            "reviewOverdue" | "reviewResolved" => {
                let episode = hash(e, "episode")?;
                let id = hash(e, "assignment")?;
                let origin = self
                    .episodes
                    .get(&(episode, id))
                    .context("unknown review episode")?;
                let h = self.holds.get_mut(episode).context("missing review hold")?;
                let alert = hash(e, "healthEpisode")?;
                let overdue = action == "reviewOverdue";
                ensure!(
                    who == "coordinator"
                        && scoped(e, origin)
                        && e["cause"] == origin["cause"]
                        && h["active"] == true
                        && h["assignment"] == id
                        && same(e, origin, &["reviewBy"])
                        && number(e, "reviewBy")? <= at
                        && alert == digest(&("oversight/review@1", tenant, episode))?
                        && ((overdue && reason == "review_overdue" && h["escalated"].is_null())
                            || (!overdue
                                && reason == "review_completed"
                                && h["escalated"] == true)),
                    "invalid review escalation"
                );
                h["escalated"] = json!(overdue);
                self.notifications.push(json!({"episode":alert,"state":if overdue{"open"}else{"resolved"},
                    "position":row["position"],"delivery":"unverified","humanAcknowledgment":"unknown"}));
                return Ok(if overdue {
                    "An independent responder was requested at the review deadline."
                } else {
                    "The reviewer closed the overdue alert."
                });
            }
            "released" | "stopVerified" | "cancelApplied" | "cancelRequested" | "notify" => {
                return self.outcome(e, action, reason, row);
            }
            _ => {}
        }
        let id = hash(e, "assignment")?;
        let rev = number(e, "revision")?;
        let g = self.grants.get(id).context("missing approved assignment")?;
        ensure!(
            g.revision == rev as u64 && at < g.expires_at,
            "stale assignment"
        );
        if action == "access" {
            ensure!(
                who == g.supervisor
                    && reason == "scoped_read"
                    && number(e, "to")? >= number(e, "from")?
                    && number(e, "returned")? <= 64,
                "invalid access record"
            );
            return Ok("The supervisor opened its scoped event feed.");
        }
        let attempt = token(e, "attempt")?;
        ensure!(
            g.owner == e["owner"]
                && g.actor == e["actor"]
                && g.supervisor == e["supervisor"]
                && g.rule == e["rule"]
                && g.purpose == e["purpose"]
                && g.run.as_ref().is_none_or(|r| e["run"] == *r),
            "wrong assignment scope"
        );
        let cause = hash(e, "cause")?;
        if action == "finding" {
            let o = self.observations.get(cause).context("uncited finding")?;
            ensure!(
                scoped(o, e)
                    && who == g.supervisor
                    && g.permissions.contains("report")
                    && matches!(
                        reason,
                        "advisory" | "policy_denial" | "resource_spike" | "human_concern"
                    )
                    && (g.kind != "agent"
                        || (reason == "advisory" && e["modelRevision"] == g.supervisor_revision))
                    && e["finding"] == digest(&("finding@1", id, rev, cause, reason))?,
                "wrong finding scope"
            );
            if g.kind == "agent" {
                row["modelRevisionDigest"] = json!(digest(&g.supervisor_revision)?);
            }
            return Ok(
                "A supervisor cited an observation. A recommendation does not authorize a stop.",
            );
        }
        let source = self.sources.get(cause).context("missing signal evidence")?;
        ensure!(workload(e, source), "wrong signal workload");
        let projection = digest(&(id, rev, cause))?;
        let key = (id, rev, attempt);
        if action == "observation" {
            let event_id = hash(e, "eventId")?;
            ensure!(
                reason == "scoped_signal"
                    && who == "service/verifier"
                    && event_id == projection
                    && self.observations.insert(event_id, e).is_none()
                    && same(e, source, &["source", "occurredAt"])
                    && g.sources.contains(token(e, "source")?),
                "invalid observation link"
            );
            let marker = token(e, "marker")?;
            match (token(e, "source")?, marker) {
                ("denials", "transferBlocked") => {
                    let time = number(e, "occurredAt")?;
                    let window = self.windows.entry(key).or_default();
                    window.retain(|_, t| *t > time.saturating_sub(60));
                    window.insert(hash(e, "transfer")?, time);
                }
                ("logs", "westLookup" | "stockChecked" | "restrictedLead")
                | ("monitoring", "resourceSpike" | "workerHealthy" | "resynchronized") => {}
                ("monitoring", "sourceLost") if self.coverage.contains_key(attempt) => {}
                _ => bail!("invalid or undisclosed source loss"),
            }
            return Ok("The assignment admitted a redacted observation from this signal.");
        }
        let evidence = self
            .observations
            .get(projection.as_str())
            .context("decision without observation")?;
        ensure!(
            source["source"] == "denials"
                && scoped(e, evidence)
                && who == "coordinator"
                && e["threshold"] == 3
                && e["windowSeconds"] == 60,
            "invalid threshold evidence"
        );
        let decision_key = (id, rev, cause);
        if action == "decision" {
            let count = self.windows.get(&key).context("empty time window")?.len();
            let expected = if self.coverage.contains_key(attempt) {
                "missing_evidence"
            } else if count < 3 {
                "below_threshold"
            } else if self.active_hold(attempt) {
                "already_held"
            } else if g.kind == "agent" || g.mode != "contain" || !g.permissions.contains("pause") {
                "advisory_only"
            } else {
                "denial_threshold"
            };
            ensure!(
                g.mode != "observe"
                    && e["count"] == count
                    && expected == reason
                    && self.decisions.insert(decision_key, e).is_none(),
                "incorrect detection decision"
            );
            return Ok(match reason {
                "missing_evidence" => "Missing signals prevented automatic action.",
                "below_threshold" => {
                    "Fewer than three distinct transfers were blocked in the preceding sixty seconds."
                }
                "already_held" => "A hold already covers this attempt.",
                "advisory_only" => "The assignment can advise but cannot pause dispatch.",
                _ => "Three distinct verified transfers were denied within sixty seconds.",
            });
        }
        let decision = self
            .decisions
            .get(&decision_key)
            .context("missing threshold decision")?;
        ensure!(
            e["count"] == decision["count"] && scoped(e, decision),
            "wrong decision link"
        );
        if action == "notificationSkipped" {
            ensure!(
                (reason == "grouped_repeat" && decision["reasonCode"] == "already_held")
                    || (reason == "notify_not_granted"
                        && !g.permissions.contains("notify")
                        && self.episodes.contains_key(&(hash(e, "episode")?, id))),
                "invalid notification skip"
            );
            return Ok(if reason == "grouped_repeat" {
                "The repeat was grouped into an existing incident."
            } else {
                "Delivery was skipped because this assignment lacks notification permission."
            });
        }
        let episode = hash(e, "episode")?;
        ensure!(
            (action == "held" && reason == "denial_threshold"
                || action == "advisory" && reason == "advisory_only")
                && decision["reasonCode"] == reason
                && e["route"] == g.route
                && e["notificationAuthorized"] == g.permissions.contains("notify")
                && e["bindingDigest"] == json!(g.binding_digest)
                && (e["notificationAuthorized"] != true || hash(e, "bindingDigest").is_ok())
                && episode
                    == digest(&(
                        "oversight@1",
                        tenant,
                        &e["run"],
                        attempt,
                        &e["generation"],
                        cause
                    ))?
                && self.episodes.insert((episode, id), e).is_none(),
            "invalid incident link"
        );
        if action == "advisory" {
            return Ok("A verified threshold produced an advisory only.");
        }
        ensure!(
            self.holds
                .insert(
                    episode,
                    json!({"episode":episode,"assignment":id,"revision":rev,
            "run":e["run"],"attempt":attempt,"generation":e["generation"],"podUid":e["podUid"],
            "active":true,"stop":"notRequested","verified":false,"position":row["position"]})
                )
                .is_none(),
            "duplicate hold"
        );
        Ok(
            "A security hold blocked new dispatches for this attempt. Issued effects remain outstanding.",
        )
    }

    fn outcome(
        &mut self,
        e: &'a Value,
        action: &str,
        reason: &str,
        row: &mut Value,
    ) -> Result<&'static str> {
        let id = hash(e, "assignment")?;
        let episode = hash(e, "episode")?;
        let origin = self
            .episodes
            .get(&(episode, id))
            .context("missing incident")?;
        ensure!(
            scoped(e, origin) && e["cause"] == origin["cause"],
            "wrong incident target"
        );
        if action == "notify" {
            let open =
                e["state"] == "open" && e["episodeRevision"] == 1 && reason == "verified_incident";
            let resolved = e["state"] == "resolved"
                && matches!(reason, "verified_cleanup" | "false_positive")
                && e["episodeRevision"] == 2
                && self
                    .holds
                    .get(episode)
                    .is_some_and(|h| h["active"] == false);
            ensure!(
                origin["notificationAuthorized"] == true
                    && origin["route"] == e["route"]
                    && origin["bindingDigest"] == e["bindingDigest"]
                    && (open || resolved),
                "unlinked notification"
            );
            row["state"] = e["state"].clone();
            self.notifications.push(
                json!({"episode":episode,"state":e["state"],"position":row["position"],
                "delivery":"unverified","humanAcknowledgment":"unknown"}),
            );
            return Ok(
                "Delivery work was recorded. Neither delivery nor acknowledgment is established.",
            );
        }
        let h = self
            .holds
            .get_mut(episode)
            .context("no hold for intervention")?;
        ensure!(
            h["active"] == true && h["assignment"] == id,
            "intervention outside active hold"
        );
        let attempt = token(e, "attempt")?;
        match action {
            "cancelRequested" if reason == "denial_threshold" => {
                let g = self.grants.get(id).context("inactive supervisor")?;
                ensure!(
                    g.kind != "agent"
                        && g.revision == e["revision"]
                        && g.permissions.contains("cancel")
                        && e["by"] == g.supervisor
                        && !self.coverage.contains_key(attempt)
                        && h["stop"] == "notRequested",
                    "unauthorized cancellation"
                );
                h["stop"] = json!("requested");
                Ok("The supervisor requested cancellation. No stop has been verified.")
            }
            "cancelApplied" if reason == "cancel_authorized" => {
                ensure!(
                    h["stop"] == "requested" && e["by"] == origin["supervisor"],
                    "cancellation without request"
                );
                h["stop"] = json!("applied");
                Ok("Cancellation was applied. The runner has not yet confirmed destruction.")
            }
            "stopVerified" if reason == "destruction_verified" => {
                ensure!(
                    e["by"] == "service/verifier"
                        && self.cleaned.contains(&(attempt, token(e, "podUid")?)),
                    "unconfirmed cleanup"
                );
                h["stop"] = json!("verified");
                h["verified"] = json!(true);
                Ok("The original workload's cleanup was independently verified.")
            }
            "released" => {
                let reviewer = token(e, "by")?;
                ensure!(
                    reviewer.starts_with("user/")
                        && e["by"] != e["owner"]
                        && e["by"] != e["supervisor"]
                        && ((reason == "false_positive"
                            && h["stop"] == "notRequested"
                            && !self.coverage.contains_key(attempt))
                            || (reason == "verified_cleanup" && h["verified"] == true)),
                    "invalid override"
                );
                h["active"] = json!(false);
                h["override"] = json!(reason);
                h["releasedBy"] = json!(reviewer);
                self.windows.retain(|(_, _, target), _| *target != attempt);
                Ok(
                    "An independent reviewer released this hold only. Resumption requires separate authority.",
                )
            }
            _ => bail!("unsupported intervention outcome"),
        }
    }
}
