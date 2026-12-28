//! The operator pins the supervisor and sets maximum response permissions.
//! Only an accepted, independently reviewed assignment enables observation.
use super::*;
use crate::domain::oversight::Record;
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
            return Ok((200, json!({"items":items,"route":self.route})));
        }
        Ok(denied())
    }
}
