//! A private review can propose a patch and request a test. Its approval
//! never authorizes inventory claims, publication or executing a recipe.
mod channel;
use super::*;
use crate::{
    connector::https::{Endpoint, Peer},
    environment::Binding,
    harness::{
        Catalog,
        connected::Snapshot,
        provider::Provider,
        worker::{Driver, Worker},
    },
};
use serde::Serialize;
use std::collections::BTreeSet;

const MAX_TURNS: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Config {
    harness: String,
    image: String,
    requester: String,
    owner: String,
    tools: Vec<String>,
    snapshot: Snapshot,
    repository: Option<Value>,
    model: Endpoint,
    #[serde(skip)]
    provider: Option<Provider>,
}

impl Config {
    pub(super) fn resolve(
        &mut self,
        base: &Path,
        place: &Placement,
        peers: (Peer, Peer),
    ) -> Result<()> {
        ensure!(
            matches!(self.harness.as_str(), "rig@1" | "pi@1" | "goose-managed@1")
                && self.image == place.image
                && self.owner.starts_with("user/")
                && self.requester.starts_with("user/"),
            "unavailable review harness or identity"
        );
        self.snapshot.digest()?;
        if let Some(repository) = &self.repository {
            ensure!(
                *repository == crate::pilot::repository::stock_repository()
                    && repository["snapshotDigest"]
                        == self.snapshot.clone().repository_snapshot().digest()?,
                "unverified repository base"
            );
        }
        let tools = self
            .tools
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        ensure!(
            tools.len() == self.tools.len()
                && tools.iter().all(|t| matches!(
                    *t,
                    "read_file" | "propose_patch" | "request_test" | "load_skill"
                ))
                && tools.contains("load_skill") == !self.snapshot.skill_pins()?.is_empty()
                && (!tools.contains("request_test") || tools.contains("propose_patch")),
            "invalid review capabilities"
        );
        let p = Provider::open(base, self.model.clone())?;
        for peer in [peers.0, peers.1] {
            ensure!(
                !p.peer().same_credential(&peer) && !p.peer().same_origin(&peer),
                "model peer must be independent"
            );
        }
        self.provider = Some(p);
        Ok(())
    }
    pub(super) fn provider(&self) -> Result<&Provider> {
        self.provider.as_ref().context("missing review provider")
    }
    pub(super) fn report(&self) -> Value {
        json!({"profile":"review","harness":self.harness,"image":self.image,
            "snapshotDigest":self.snapshot.digest().ok(),"tools":self.tools,"model":"code-review",
            "maximumMicros":0,"maximumTurns":MAX_TURNS,"offlineExecution":false,"publication":false})
    }
    fn live(&self, s: &Site<'_>) -> bool {
        let a = &s.a;
        let parents = a.graph.restrictive(SUPPORT);
        !s.locked
            && !a.suspended
            && !a.personal
            && !a.governance_due(s.now)
            && a.delegators_valid()
            && a.graph.validate(SUPPORT).is_ok()
            && parents.contains(STOCK)
            && parents.contains(&self.requester)
            && parents.iter().all(|id| a.human(id) || a.accepted(id))
            && [SUPPORT, STOCK, INVENTORY]
                .iter()
                .all(|actor| a.accepted(actor))
            && a.owners.get(SUPPORT) == Some(&self.owner)
            && a.can_invoke(&self.requester)
            && a.person(&self.requester) == self.requester
            && a.revision >= a.minimum
            && s.now < a.expires
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Draft {
    request_key: String,
    actor: String,
    actor_version: u64,
    profile: String,
    harness: Option<String>,
    input: String,
    deadline: i64,
    tools: Vec<String>,
    #[serde(default)]
    optional_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skills: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Review {
    draft: Draft,
    intent: Value,
    digest: String,
    status: String,
    votes: BTreeSet<String>,
    session: Session,
}

#[derive(Serialize, Deserialize, Default)]
struct Session {
    started: bool,
    discovered: bool,
    events: Vec<(String, Value)>,
    pending: Option<String>,
    usage: Vec<Value>,
    history: Vec<Value>,
    reply: Option<Value>,
    patch: Option<Value>,
    test: Option<Value>,
    terminal: Option<Value>,
}

fn load(s: &Site<'_>, run: &str) -> Result<Option<Review>> {
    let row: Option<String> =
        s.db.query_row(
            "SELECT record FROM review_runs WHERE tenant=?1 AND run=?2",
            params![s.a.tenant, run],
            |r| r.get(0),
        )
        .optional()?;
    row.map(|v| serde_json::from_str(&v).context("invalid review record"))
        .transpose()
}

impl Review {
    fn save(&self, s: &Site<'_>, kind: &str, subject: &str) -> Result<()> {
        let run = &self.intent["run"];
        s.db.execute(
            "INSERT INTO review_runs(tenant,run,record) VALUES(?1,?2,?3)
            ON CONFLICT(tenant,run) DO UPDATE SET record=excluded.record",
            params![
                s.a.tenant,
                run["run"].as_str().context("run")?,
                serde_json::to_string(self)?
            ],
        )?;
        s.event(kind,json!({"subject":subject,"run":run["run"],"attempt":run["attempt"],"digest":self.digest,
            "status":self.status,"sequence":self.session.events.len(),"eventDigest":self.session.events.last().map(|e|&e.0),
            "pending":self.session.pending,"turns":self.session.usage.len(),"reviewRecordDigest":digest(self)?,
            "usageDigest":digest(&self.session.usage)?,"resultDigest":digest(&self.session.terminal)?}))
    }
    fn preview(&self) -> Value {
        let id = &self.intent["run"]["run"];
        json!({"runId":id,"operationId":id,"requestId":id,"revision":1,"status":self.status,
            "intent":self.intent,"digest":self.digest,"independentVotes":self.votes.len()})
    }
    fn reviewer(&self, a: &Authority, who: &str) -> bool {
        a.human(who)
            && a.person(who) == who
            && who != self.intent["requester"]
            && a.reviewers.contains(who)
            && a.issuer_role(who, "reviewer")
    }
}

impl Config {
    fn resolve_draft(
        &self,
        s: &Site<'_>,
        place: &Placement,
        d: &Draft,
    ) -> Result<(Value, Binding, Catalog)> {
        ensure!(
            self.live(s)
                && d.profile == "review"
                && d.actor == SUPPORT
                && d.actor_version == 1
                && d.harness.as_ref().is_none_or(|h| h == &self.harness)
                && (1..=128).contains(&d.request_key.len())
                && !d.input.trim().is_empty()
                && !d.input.contains('\0')
                && serde_json::to_vec(&d.input)?.len() <= 4096
                && d.deadline > s.now
                && d.deadline <= s.now + 300
                && d.deadline <= s.a.expires,
            "unavailable"
        );
        let mut seen = BTreeSet::new();
        ensure!(
            d.tools
                .iter()
                .chain(&d.optional_tools)
                .all(|t| t.len() <= 64 && seen.insert(t))
                && seen.len() <= 16
                && !d.optional_tools.iter().any(|t| t == "load_skill")
                && d.tools.iter().any(|t| t == "load_skill") == !d.skills.is_empty()
                && d.tools.iter().all(|t| self.tools.contains(t)),
            "unavailable"
        );
        let tools = self
            .tools
            .iter()
            .filter(|t| seen.contains(*t))
            .cloned()
            .collect::<Vec<_>>();
        ensure!(
            !tools.iter().any(|t| t == "request_test")
                || tools.iter().any(|t| t == "propose_patch"),
            "unavailable"
        );
        let omitted = d
            .optional_tools
            .iter()
            .filter(|t| !tools.contains(t))
            .collect::<Vec<_>>();
        let run = format!(
            "review-{}",
            digest(&(&s.a.tenant, &self.requester, "review", &d.request_key))?
        );
        let attempt = format!("r-{}", &run[7..39]);
        let binding = Binding {
            tenant: s.a.tenant.clone(),
            actor: SUPPORT.into(),
            owner: self.owner.clone(),
            grant_revision: s.a.revision_of_grants,
            policy_revision: s.a.revision,
            budget: "private-free".into(),
            run,
            attempt,
            generation: 1,
            expires_at: d.deadline,
        };
        let selected = self.snapshot.select(&d.skills)?;
        let catalog = selected.catalog(&binding, &tools)?;
        let driver = Driver::resolve(&self.harness)?;
        Worker::project(driver, &catalog)?;
        let mut intent = json!({"requester":self.requester,"owner":self.owner,"actor":SUPPORT,"profile":"review","binding":binding,
            "run":{"run":binding.run,"attempt":binding.attempt,"generation":1,"deadline":d.deadline,"placement":place},
            "generation":s.generation,"authority":s.a.basis("review"),"harness":self.harness,"upstream":driver.inventory(),
            "catalog":catalog,"catalogDigest":environment::digest(&catalog)?,"snapshotDigest":selected.digest()?,
            "input":d.input,"omitted":omitted,"provider":self.provider()?.pin(),"destination":self.provider()?.peer().origin(),
            "maximumMicros":0,"maximumTurns":MAX_TURNS,"reviewQuorum":s.a.quorum()});
        if !d.skills.is_empty() {
            intent["skills"] = json!(selected.skill_pins()?);
        }
        intent["payer"] = json!(s.a.payer);
        if let Some(repository) = &self.repository {
            intent["repository"] = repository.clone();
            if tools.iter().any(|t| t == "request_test") {
                intent["testScope"] = crate::pilot::repository::stock_test_scope();
            }
        }
        Ok((intent, binding, catalog))
    }
    fn current(&self, s: &Site<'_>, place: &Placement, r: &Review) -> Result<(Binding, Catalog)> {
        let (intent, b, c) = self.resolve_draft(s, place, &r.draft)?;
        ensure!(
            r.intent == intent
                && digest(&intent)? == r.digest
                && r.votes.iter().all(|v| r.reviewer(&s.a, v)),
            "review withdrawn"
        );
        Ok((b, c))
    }
    fn approved(&self, s: &Site<'_>, place: &Placement, r: &Review) -> Result<(Binding, Catalog)> {
        ensure!(
            r.status == "approved" && r.votes.len() == s.a.quorum(),
            "not approved"
        );
        self.current(s, place, r)
    }
}

pub(super) fn matches(method: &str, parts: &[&str], body: &Value) -> bool {
    matches!((method,parts),("POST",["runs"]) if body["profile"]=="review")
        || matches!(parts,["runs"|"requests",id,..] if id.starts_with("review-"))
}

impl Coordinator {
    pub(super) fn review_config(&self) -> Option<&Config> {
        self.cfg.execution.as_ref()?.review.as_ref()
    }
    pub(super) fn review_active(&self, s: &Site<'_>, place: &Placement, id: &str) -> Result<bool> {
        let Some(r) = load(s, id)? else {
            return Ok(false);
        };
        Ok(self
            .review_config()
            .is_some_and(|cfg| cfg.approved(s, place, &r).is_ok()))
    }
    pub(super) fn review_inbox(
        &self,
        s: &Site<'_>,
        c: &Caller,
        items: &mut Vec<Value>,
    ) -> Result<()> {
        let (Some(cfg), Some(place)) = (self.review_config(), self.cfg.placement.as_ref()) else {
            return Ok(());
        };
        if !cfg.live(s) {
            return Ok(());
        }
        let mut stmt=s.db.prepare("SELECT record FROM review_runs WHERE tenant=?1
            AND json_extract(record,'$.status')='pending' AND json_extract(record,'$.draft.deadline')>?2
            ORDER BY rowid DESC LIMIT 100")?;
        for raw in stmt.query_map(params![c.tenant, s.now], |r| r.get::<_, String>(0))? {
            let r: Review = serde_json::from_str(&raw?)?;
            if ((c.role == "reviewer"
                && r.reviewer(&s.a, &c.subject)
                && !r.votes.contains(&c.subject))
                || (c.role == "requester" && c.subject == cfg.requester))
                && cfg.current(s, place, &r).is_ok()
            {
                // Only return a reference in lists. The approved task is
                // visible to a reviewer through the individual detail route.
                items.push(
                    json!({"requestId":r.intent["run"]["run"],"digest":r.digest,"revision":1,
                    "profile":"review","status":r.status,"expires":r.draft.deadline}),
                );
            }
        }
        Ok(())
    }
    pub(super) fn review_management(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: Value,
    ) -> Result<Reply> {
        let who = &c.subject;
        if let ("POST", ["runs", id, "cancel"], "operator" | "requester" | "owner") =
            (method, parts, c.role.as_str())
        {
            let Some(mut r) = load(s, id)? else {
                return Ok(denied());
            };
            if !(c.role == "operator"
                || (c.role == "requester" && r.intent["requester"] == *who)
                || (c.role == "owner" && s.a.owners.get(SUPPORT) == Some(who)))
            {
                return Ok(denied());
            }
            if body != json!({"revision":1}) {
                return Ok(conflict());
            }
            if r.status == "approved" {
                Queue::cancel(s.db, &c.tenant, id)?;
            }
            r.status = "cancelled".into();
            r.save(s, "reviewCancelled", who)?;
            return Ok((200, json!({"runId":id,"status":"cancelled","revision":1})));
        }
        let (Some(cfg), Some(place)) = (self.review_config(), self.cfg.placement.as_ref()) else {
            return Ok(denied());
        };
        if !cfg.live(s) {
            return Ok(denied());
        }
        if method == "POST"
            && matches!(parts, ["runs"] | ["access", "preview"])
            && c.role == "requester"
            && *who == cfg.requester
        {
            let draft: Draft = parse(body)?;
            let Ok((intent, b, _)) = cfg.resolve_draft(s, place, &draft) else {
                return Ok(refuse(503, "unavailable"));
            };
            if parts == ["access", "preview"] {
                return Ok((
                    200,
                    json!({"dispatch":false,"intent":intent,"digest":digest(&intent)?}),
                ));
            }
            if let Some(old) = load(s, &b.run)? {
                return Ok(
                    if old.intent == intent && digest(&old.draft)? == digest(&draft)? {
                        (200, old.preview())
                    } else {
                        conflict()
                    },
                );
            }
            let r = Review {
                draft,
                digest: digest(&intent)?,
                intent,
                status: "pending".into(),
                votes: BTreeSet::new(),
                session: Session::default(),
            };
            r.save(s, "reviewRequested", who)?;
            return Ok((202, r.preview()));
        }
        let Some(id) = parts.get(1) else {
            return Ok(denied());
        };
        let Some(mut r) = load(s, id)? else {
            return Ok(denied());
        };
        if r.intent["requester"] != cfg.requester || r.intent["owner"] != cfg.owner {
            return Ok(denied());
        }
        match (method, parts, c.role.as_str()) {
            ("GET", ["requests", _], "reviewer") if r.reviewer(&s.a, who) => Ok((200, r.preview())),
            ("GET", ["runs", _], "requester") if *who == cfg.requester => {
                let mut v = r.preview();
                if let Ok(a) = Queue::get(s.db, &c.tenant, id) {
                    v["assignment"] =
                        json!({"phase":a["phase"],"attempt":a["attempt"],"outcome":a["outcome"]});
                }
                v["reviewers"] = json!(r.votes);
                v["usage"] = json!(r.session.usage);
                v["unresolved"] = json!(r.session.pending.is_some());
                if r.status == "approved"
                    && let Some(result) = &r.session.terminal
                {
                    v["result"] = result.clone();
                    // A worker's result is only an observation. Exporting the
                    // snapshot requires a successful exit and host cleanup.
                    if let Some(output) = result.get("output")
                        && v["assignment"]["phase"] == "cleaned"
                        && v["assignment"]["outcome"] == "succeeded"
                        && r.session.pending.is_none()
                        && r.session.patch.is_some()
                        && r.intent["authority"] == s.a.basis("review")
                        && let Ok(selected) = cfg.snapshot.select(&r.draft.skills)
                        && r.intent["snapshotDigest"] == selected.digest()?
                    {
                        v["artifacts"] =
                            json!({"output":output,"patch":r.session.patch,"snapshot":selected});
                        if let Some(test) = &r.session.test {
                            v["artifacts"]["testRequest"] = test.clone();
                        }
                    }
                }
                Ok((200, v))
            }
            ("POST", ["requests", _, "decisions"], "reviewer")
                if c.fresh && r.reviewer(&s.a, who) =>
            {
                if r.status != "pending" || cfg.current(s, place, &r).is_err() {
                    return Ok(denied());
                }
                let decision = &body["decision"];
                if body != json!({"revision":1,"digest":r.digest,"decision":decision}) {
                    return Ok(conflict());
                }
                if decision == "refuse" {
                    r.status = "refused".into();
                } else if decision == "approve" && r.votes.insert(who.clone()) {
                    if r.votes.len() == s.a.quorum() {
                        Queue::enqueue(s.db, &c.tenant, r.intent["run"].clone(), s.now)?;
                        r.status = "approved".into();
                    }
                } else {
                    return Ok(denied());
                }
                r.save(s, "reviewDecision", who)?;
                Ok((200, r.preview()))
            }
            _ => Ok(denied()),
        }
    }
}
