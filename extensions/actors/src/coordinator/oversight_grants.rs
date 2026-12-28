//! The operator pins the supervisor and sets maximum response permissions.
//! Only an accepted, independently reviewed assignment enables observation.
use super::*;
use crate::domain::oversight::{Approved, Assignment, Candidate, Record};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: usize = 16;
const ROUTE: &str = "critical-on-call";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    route: String,
    supervisors: Vec<Registration>,
    #[serde(skip)]
    bindings: BTreeMap<String, String>,
    #[serde(skip)]
    execution: bool,
    #[serde(skip)]
    notification: Option<Value>,
}

impl Config {
    pub(super) fn registers(&self, id: &str) -> bool {
        self.supervisors.iter().any(|r| r.id == id)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    id: String,
    owner: String,
    revision: String,
    #[serde(default)]
    permissions: BTreeSet<String>,
}
impl Registration {
    fn kind(&self) -> &'static str {
        match self.id.as_str() {
            "service/watch" => "service",
            "agent/watch" => "agent",
            _ => "human",
        }
    }
}

/// Project only references from this component and tenant. Channel credentials
/// and contact addresses stay with the separately operated sender. A referenced
/// route is not proof that a sender is live or that delivery succeeded.
fn notification(tenant: &str) -> Result<Option<Value>> {
    let definition: Value =
        serde_yaml::from_str(include_str!("../../contract/17-notification-route.yaml"))?;
    let route = &definition["route"];
    ensure!(route["id"] == ROUTE, "unexpected notification route");
    let binding = definition["bindings"]
        .as_array()
        .context("notification bindings")?
        .iter()
        .find(|v| {
            v["component"] == "transfer-oversight"
                && v["routeRef"] == ROUTE
                && v["scope"] == format!("tenant/{tenant}")
        });
    Ok(binding.map(|b| {
        json!({"component":b["component"],"route":ROUTE,"routeRevision":route["revision"],
        "bindingRevision":b["revision"],"recipients":b["destinations"],"stages":route["stages"],
        "ackDeadlineSeconds":route["ackDeadlineSeconds"],"delivery":"unverified"})
    }))
}

impl Settings {
    pub(super) fn validate_oversight(&mut self, transport: &api::Management) -> Result<()> {
        let entries = transport.identities();
        let pins = entries.iter().filter(|e| e.role == "supervisor").count();
        if self.oversight.is_none() {
            ensure!(
                pins == 0,
                "supervisor credentials require oversight settings"
            );
            return Ok(());
        }
        let a = self.initial_authority()?;
        let config = self.oversight.as_mut().context("oversight settings")?;
        ensure!(
            config.route == ROUTE
                && (1..=LIMIT).contains(&pins)
                && pins == config.supervisors.len()
                && self.governance.is_none()
                && self.issuer.is_none()
                && self.review_quorum.unwrap_or(1) == 1,
            "unsupported oversight enrollment"
        );
        config.execution = self.placement.is_some();
        config.notification = notification(&a.tenant)?;
        for r in &config.supervisors {
            let pin = |role: &str, id: &str| {
                let mut matches = entries
                    .iter()
                    .filter(|e| e.tenant == a.tenant && e.role == role && e.subject == id);
                let leaf = matches.next().context("missing oversight identity")?;
                ensure!(matches.next().is_none(), "ambiguous oversight identity");
                Ok::<_, anyhow::Error>(leaf.sha256.to_ascii_lowercase())
            };
            let leaf = pin("supervisor", &r.id)?;
            let owner = pin("owner", &r.owner)?;
            let kind = r.kind();
            ensure!(
                a.human(&r.owner)
                    && a.person(&r.owner) == r.owner
                    && a.directory_role(&r.owner, "owner")
                    && r.id != r.owner
                    && !a.reviewers.contains(&r.id)
                    && entries.iter().any(|e| e.tenant == a.tenant
                        && e.role == "reviewer"
                        && e.subject != r.owner
                        && a.human(&e.subject)
                        && a.reviewers.contains(&e.subject)),
                "independent oversight owner and reviewer required"
            );
            if kind == "human" {
                ensure!(
                    a.human(&r.id) && a.person(&r.id) == r.id && r.revision == "human",
                    "unknown human supervisor"
                );
            } else {
                ensure!(
                    r.revision
                        .strip_prefix("sha256:")
                        .is_some_and(|s| s.len() == 64
                            && s.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
                    "pin supervisor revision"
                );
            }
            ensure!(
                r.permissions.iter().all(|p| match p.as_str() {
                    "report" | "notify" => true,
                    "pause" | "cancel" => kind != "agent",
                    _ => false,
                }),
                "unsupported oversight response permission"
            );
            let binding = digest(&(
                "oversight-enrollment@1",
                &a.tenant,
                &config.route,
                r,
                config.execution,
                config
                    .notification
                    .as_ref()
                    .filter(|_| r.permissions.contains("notify")),
                leaf,
                owner,
            ))?;
            ensure!(
                config.bindings.insert(r.id.clone(), binding).is_none(),
                "duplicate supervisor"
            );
        }
        Ok(())
    }
}

pub(super) fn reconcile(s: &mut Site<'_>, config: Option<&Config>) -> Result<()> {
    if s.locked {
        return Ok(());
    }
    let mut changed = Vec::new();
    for (id, r) in &s.a.oversight {
        let binding = config.and_then(|c| c.bindings.get(id));
        if r.current
            .as_ref()
            .is_some_and(|v| Some(&v.proposal.binding) != binding)
            || r.pending
                .as_ref()
                .is_some_and(|p| Some(&p.binding) != binding)
        {
            changed.push(id.clone());
        }
    }
    for id in changed {
        let previous = s.a.oversight.get(&id).context("missing assignment")?;
        let revision = previous
            .revision
            .checked_add(1)
            .context("oversight revision")?;
        s.event("oversightChanged",json!({"supervisor":id,"before":previous,"after":null,
            "revision":revision,"reasonCode":"registration_changed",
            "explanation":"Supervisor enrollment changed. Access and pending reviews were revoked. Holds remain in force.",
            "route":ROUTE}))?;
        s.a.oversight.insert(
            id,
            Record {
                revision,
                ..Record::default()
            },
        );
    }
    Ok(())
}

pub(super) fn matches(parts: &[&str], body: &Value) -> bool {
    matches!(
        parts,
        ["actors", "support", "changes"] | ["access", "preview"]
    ) && matches!(
        body["change"].as_str(),
        Some(
            "inspectOversight"
                | "proposeOversight"
                | "reviewOversight"
                | "pauseOversight"
                | "revokeOversight"
                | "restoreOversight"
        )
    )
}

impl Config {
    pub(super) fn report(&self) -> Value {
        json!({"registered":self.supervisors.len(),"target":SUPPORT,"route":self.route,
            "review":"independent","automaticReview":false})
    }
    pub(super) fn handle(
        &self,
        s: &mut Site<'_>,
        directory: &identity::Directory,
        c: &Caller,
        parts: &[&str],
        body: Value,
    ) -> Result<Reply> {
        let assigned = s.a.owners.get(SUPPORT);
        let owner = c.role == "owner"
            && assigned == Some(&c.subject)
            && s.a.human(&c.subject)
            && directory.enrolled_owner(&c.tenant, &c.subject);
        let reviewer = c.role == "reviewer"
            && s.a.human(&c.subject)
            && s.a.person(&c.subject) == c.subject
            && s.a.reviewers.contains(&c.subject)
            && assigned != Some(&c.subject);
        if s.locked || !c.fresh || !(owner || reviewer || c.role == "operator") {
            return Ok(denied());
        }
        if parts == ["actors", "support", "changes"] && body == json!({"change":"inspectOversight"})
        {
            let mut items = vec![];
            for registration in &self.supervisors {
                let state =
                    s.a.oversight
                        .get(&registration.id)
                        .cloned()
                        .unwrap_or_default();
                let active = s.a.oversight_for(&registration.id, s.generation, s.now);
                items.push(
                    json!({"registration":registration,"revision":state.revision,"active":active,
                    "pending":state.pending,"previous":state.previous,"enabled":active.is_some()}),
                );
            }
            return Ok((
                200,
                json!({"items":items,"route":self.route, "notification": self.notification}),
            ));
        }
        self.change(s, directory, c, parts == ["access", "preview"], body)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Draft {
    mode: String,
    run: Option<String>,
    sources: BTreeSet<String>,
    fields: BTreeSet<String>,
    permissions: BTreeSet<String>,
    expires_at: i64,
    escalation_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    decision: String,
    digest: String,
}

fn reason_valid(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.contains(char::is_control)
}

fn pending_digest(p: &Candidate) -> Result<String> {
    let mut unsigned = p.clone();
    unsigned.digest.clear();
    digest(&("oversight-proposal@1", unsigned))
}

/// A change is checked by the current policy with the exact proposed grant
/// as its workload. Remote policy reads run in the same prefetch as governance.
pub(super) fn inputs(s: &Site<'_>, c: &Caller, body: &Value) -> Result<Vec<Value>> {
    if !c.fresh || !s.a.human(&c.subject) || s.a.person(&c.subject) != c.subject {
        return Ok(vec![]);
    }
    let (check, subject, scope) = match (body["change"].as_str(), c.role.as_str()) {
        (Some("proposeOversight" | "restoreOversight"), "owner")
            if s.a.owners.get(SUPPORT) == Some(&c.subject) =>
        {
            ("mayAcceptOwnership", &c.subject, digest(body)?)
        }
        (Some("reviewOversight"), "reviewer") if s.a.reviewers.contains(&c.subject) => {
            let Some(p) = body["supervisor"]
                .as_str()
                .and_then(|id| s.a.oversight.get(id))
                .and_then(|r| r.pending.as_ref())
            else {
                return Ok(vec![]);
            };
            if body["digest"] != p.digest
                || c.subject == p.owner
                || c.subject == p.assignment.supervisor
            {
                return Ok(vec![]);
            }
            ("mayReview", &p.owner, p.digest.clone())
        }
        _ => return Ok(vec![]),
    };
    let proposal = s.a.catalog_probe()?;
    Ok(vec![s.a.policy_input(
        &proposal,
        subject,
        check,
        json!({"type":"human","id":c.subject,"rights":[check]}),
        &format!("oversight/{scope}"),
    )])
}

fn live_run(s: &Site<'_>, run: &str) -> Result<bool> {
    if !api::valid_id(run) {
        return Ok(false);
    }
    let attempts = Queue::snapshot(s.db, &s.a.tenant)?;
    let Some(attempt) = attempts["items"]
        .as_array()
        .context("assignments")?
        .iter()
        .find(|entry| entry["run"] == run && entry["tenant"] == s.a.tenant)
    else {
        return Ok(false);
    };
    let launch = s.get(run)?;
    Ok(launch.intent["actor"] == SUPPORT
        && launch.intent["run"]["run"] == run
        && launch.intent["run"]["generation"] == attempt["generation"]
        && launch.intent["tenant"] == s.a.tenant
        && launch.generation == s.generation
        && launch.attempt == attempt["attempt"]
        && !launch.cancelled
        && launch.valid_review(&s.a, s.now)
        && digest(&launch.intent)? == launch.digest
        && attempt["deadline"].as_i64().is_some_and(|t| t > s.now)
        && attempt["outcome"].is_null())
}

impl Registration {
    fn permits(&self, s: &Site<'_>, a: &Assignment) -> Result<bool> {
        let sources = |v: &str| a.sources.contains(v);
        let allows = |v: &str| a.permissions.contains(v);
        let responds = allows("pause") || allows("cancel");
        let valid = self.id == a.supervisor
            && self.owner == a.owner
            && a.tenant == s.a.tenant
            && a.actor == SUPPORT
            && a.supervisor_revision == self.revision
            && self.kind() == a.kind
            && s.a.owners.get(SUPPORT) == Some(&self.owner)
            && s.a.person(&self.owner) == self.owner
            && [SUPPORT, STOCK, INVENTORY]
                .iter()
                .all(|id| s.a.accepted(id))
            && !s.a.suspended
            && !s.a.personal
            && s.a.revision >= s.a.minimum
            && !s.a.governance_due(s.now)
            && (a.kind != "human"
                || (s.a.human(&a.supervisor) && s.a.person(&a.supervisor) == a.supervisor))
            && a.expires_at > s.now
            && a.expires_at <= s.now.saturating_add(86400)
            && a.expires_at <= s.a.expires
            && (30..=900).contains(&a.escalation_seconds)
            && !a.sources.is_empty()
            && a.sources
                .iter()
                .all(|v| matches!(v.as_str(), "logs" | "monitoring" | "denials"))
            && !a.fields.is_empty()
            && a.fields
                .iter()
                .all(|v| matches!(v.as_str(), "marker" | "reason"))
            && a.permissions.is_subset(&self.permissions)
            && a.route == ROUTE
            && match a.mode.as_str() {
                "observe" => !responds && !allows("notify"),
                "alert" => !responds && allows("notify") && sources("denials"),
                "contain" => {
                    responds && sources("denials") && sources("monitoring") && a.kind != "agent"
                }
                _ => false,
            };
        if !valid {
            return Ok(false);
        }
        if let Some(run) = &a.run {
            return live_run(s, run);
        }
        Ok(true)
    }
}

fn changed(
    s: &mut Site<'_>,
    c: &Caller,
    id: &str,
    before: &Record,
    next: Record,
    reason: &str,
    outcome: (&str, &str),
) -> Result<()> {
    let (code, explanation) = outcome;
    s.event(
        "oversightChanged",
        json!({"supervisor":id,"by":c.subject,"role":c.role,"actor":SUPPORT,
        "before":before,"after":next,"revision":next.revision,"reasonCode":code,
        "explanation":explanation,"reasonDigest":digest(&reason)?,"route":ROUTE}),
    )?;
    s.a.oversight.insert(id.into(), next);
    Ok(())
}

impl Config {
    fn change(
        &self,
        s: &mut Site<'_>,
        directory: &identity::Directory,
        c: &Caller,
        preview: bool,
        body: Value,
    ) -> Result<Reply> {
        let (Some(command), Some(who), Some(revision), Some(reason)) = (
            body["change"].as_str(),
            body["supervisor"].as_str(),
            body["revision"].as_u64(),
            body["reason"].as_str().filter(|r| reason_valid(r)),
        ) else {
            return Ok(refuse(400, "invalid_input"));
        };
        let Some(reg) = self.supervisors.iter().find(|v| v.id == who) else {
            return Ok(denied());
        };
        let before = s.a.oversight.get(who).cloned().unwrap_or_default();
        if before.revision != revision {
            return Ok(conflict());
        }
        let mut next = before.clone();
        let mut args = body.clone();
        for key in ["change", "supervisor", "revision", "reason"] {
            args.as_object_mut().context("invalid_input")?.remove(key);
        }
        let owner = c.role == "owner" && reg.owner == c.subject;
        if matches!(command, "revokeOversight" | "pauseOversight") {
            if preview || !(owner || c.role == "operator") || args != json!({}) {
                return Ok(denied());
            }
            let pause = command == "pauseOversight";
            if (pause && before.current.is_none())
                || (before.current.is_none()
                    && before.pending.is_none()
                    && before.previous.is_none())
            {
                return Ok(conflict());
            }
            next.revision = revision.checked_add(1).context("oversight revision")?;
            next.previous = next
                .current
                .take()
                .filter(|_| pause)
                .map(|current| current.proposal.assignment);
            next.pending = None;
            let status = if pause { "paused" } else { "revoked" };
            let result = json!({"status":status,"revision":next.revision,"holdsReleased":false});
            changed(
                s,
                c,
                who,
                &before,
                next,
                reason,
                (
                    status,
                    "New observation and intervention stopped. Existing holds and evidence were preserved.",
                ),
            )?;
            return Ok((200, result));
        }
        if !directory.enrolled_owner(&c.tenant, &reg.owner) {
            return Ok(denied());
        }
        let binding = self.bindings.get(who).context("registration")?;
        let basis = s.a.oversight_basis(s.generation)?;
        let checks = inputs(s, c, &body)?;
        let policy_ok = || {
            checks.len() == 1
                && s.a.check_record(&checks[0], s.now)["result"]["decision"] == "allow"
        };
        if command == "reviewOversight" {
            if preview || c.role != "reviewer" || !policy_ok() {
                return Ok(denied());
            }
            let Ok(review) = serde_json::from_value::<Review>(args) else {
                return Ok(refuse(400, "invalid_input"));
            };
            let Some(proposal) = next.pending.take() else {
                return Ok(conflict());
            };
            if proposal.digest != review.digest
                || pending_digest(&proposal)? != review.digest
                || proposal.basis != basis
                || proposal.binding != *binding
                || proposal.owner != reg.owner
                || proposal.proposed_at > s.now
                || proposal.deadline <= s.now
                || !reg.permits(s, &proposal.assignment)?
                || revision.checked_add(1) != Some(proposal.assignment.revision)
            {
                return Ok(conflict());
            }
            if review.decision == "refuse" {
                changed(
                    s,
                    c,
                    who,
                    &before,
                    next,
                    reason,
                    (
                        "refused",
                        "The reviewer refused the proposed assignment. Existing permissions did not change.",
                    ),
                )?;
                return Ok((200, json!({"status":"refused","revision":revision})));
            }
            if review.decision != "approve"
                || (proposal.assignment.mode == "contain" && !self.execution)
            {
                return Ok(denied());
            }
            let assignment = &proposal.assignment;
            let result =
                json!({"status":"active","revision":assignment.revision,"assignment":assignment});
            next.revision = assignment.revision;
            next.previous = next
                .current
                .take()
                .map(|previous| previous.proposal.assignment);
            next.current = Some(Approved {
                proposal,
                reviewer: c.subject.clone(),
                approved_at: s.now,
            });
            changed(
                s,
                c,
                who,
                &before,
                next,
                reason,
                (
                    "approved",
                    "An independent reviewer approved the exact owner-accepted assignment.",
                ),
            )?;
            return Ok((200, result));
        }
        if !preview && (!owner || !policy_ok()) {
            return Ok(denied());
        }
        let new_revision = revision.checked_add(1).context("oversight revision")?;
        let assignment = match command {
            "restoreOversight" if args == json!({}) => {
                let Some(mut old) = before.previous.clone() else {
                    return Ok(conflict());
                };
                old.revision = new_revision;
                old
            }
            "proposeOversight" => {
                let Ok(draft) = serde_json::from_value::<Draft>(args) else {
                    return Ok(refuse(400, "invalid_input"));
                };
                Assignment {
                    tenant: c.tenant.clone(),
                    id: digest(&("watch@1", &c.tenant, who))?,
                    revision: new_revision,
                    supervisor: who.into(),
                    kind: reg.kind().into(),
                    supervisor_revision: reg.revision.clone(),
                    owner: reg.owner.clone(),
                    actor: SUPPORT.into(),
                    run: draft.run,
                    mode: draft.mode,
                    purpose: "preventUnauthorizedTransfers".into(),
                    route: self.route.clone(),
                    sources: draft.sources,
                    fields: draft.fields,
                    permissions: draft.permissions,
                    expires_at: draft.expires_at,
                    escalation_seconds: draft.escalation_seconds,
                    rule: "blocked-transfers@1".into(),
                }
            }
            _ => return Ok(refuse(400, "invalid_input")),
        };
        if !reg.permits(s, &assignment)? {
            return Ok(denied());
        }
        let notify = assignment.permissions.contains("notify");
        if preview {
            let missing: Vec<_> = ["logs", "monitoring", "denials"]
                .into_iter()
                .filter(|v| !self.execution || !assignment.sources.contains(*v))
                .collect();
            let view = json!({"assignment":assignment,"status":"preview","missingSources":missing,
                "pauseAvailable":self.execution && assignment.permissions.contains("pause"),
                "runCancellationAvailable":self.execution && assignment.permissions.contains("cancel"),
                "coverage":"unverified","requiresIndependentReview":true,"dispatch":false,
                "notification":self.notification.as_ref().filter(|_|notify),
                "missingNotificationBinding":notify && self.notification.is_none(),"automaticReview":false,
                "sample":{"mode":"observe","reasonCode":"denial_threshold","distinctTransfers":3,"windowSeconds":60,"effects":[]}
            });
            return Ok((200, view));
        }
        if (notify && self.notification.is_none())
            || (assignment.mode == "contain" && !self.execution)
        {
            return Ok(denied());
        }
        let reason_digest = digest(&reason)?;
        if let Some(old) = &before.pending
            && old.deadline > s.now
            && old.basis == basis
        {
            if old.assignment != assignment || old.reason_digest != reason_digest {
                return Ok(conflict());
            }
            return Ok((
                202,
                json!({"status":"pending","revision":revision,"digest":old.digest,"assignment":assignment}),
            ));
        }
        let mut p = Candidate {
            owner: c.subject.clone(),
            deadline: assignment.expires_at.min(s.now.saturating_add(300)),
            assignment,
            nonce: id()?,
            reason_digest,
            proposed_at: s.now,
            binding: binding.clone(),
            basis,
            digest: String::new(),
        };
        p.digest = pending_digest(&p)?;
        let view = json!({"status":"pending","revision":revision,"digest":p.digest,"assignment":p.assignment});
        next.pending = Some(p);
        changed(
            s,
            c,
            who,
            &before,
            next,
            reason,
            (
                "proposed",
                "The responsible owner accepted the scope. Independent review is required before activation.",
            ),
        )?;
        Ok((202, view))
    }
}
