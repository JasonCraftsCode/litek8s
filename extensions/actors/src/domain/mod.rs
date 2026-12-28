//! The synthetic catalog is deliberately narrow. A new function must define
//! its own invocation scope, execution grant, reviewer and result projection.
pub(crate) mod directory;
pub(crate) mod governance;
pub mod oversight;
use crate::{
    contract::{Proposal, digest},
    policy::{Catalog, Engine, Evidence, Prepared, Reason, combine},
};
use anyhow::{Context, Result, ensure};
use governance::Governance;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::sync::Arc;

pub const SUPPORT: &str = "agent/support";
pub const STOCK: &str = "service/stock";
pub const INVENTORY: &str = "service/inventory";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Restrictive,
    Delegating,
    Supervising,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    pub id: String,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub duties: Set<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Graph {
    pub parents: Map<String, Vec<Parent>>,
    pub roots: Set<String>,
}
impl Graph {
    /// Validate every path, including supervisory edges. A second edge to
    /// the same principal can impose an additional role, never remove one.
    pub fn validate(&self, actor: &str) -> Result<()> {
        fn visit(
            g: &Graph,
            id: &str,
            path: &mut Set<String>,
            done: &mut Set<String>,
        ) -> Result<()> {
            if done.contains(id) {
                return Ok(());
            }
            ensure!(
                path.len() < 32 && path.insert(id.into()),
                "parent cycle or excessive depth"
            );
            let edges = g.parents.get(id).map(Vec::as_slice).unwrap_or_default();
            ensure!(
                g.roots.contains(id) || edges.iter().any(|e| e.role == Role::Restrictive),
                "unreviewed root"
            );
            for edge in edges {
                visit(g, &edge.id, path, done)?;
            }
            path.remove(id);
            done.insert(id.into());
            Ok(())
        }
        visit(self, actor, &mut Set::new(), &mut Set::new())
    }
    pub fn restrictive(&self, actor: &str) -> Set<String> {
        let mut out = Set::new();
        let mut todo = vec![actor];
        while let Some(id) = todo.pop() {
            for edge in self.parents.get(id).into_iter().flatten() {
                if edge.role == Role::Restrictive && out.insert(edge.id.clone()) {
                    todo.push(&edge.id);
                }
            }
        }
        out
    }
    pub fn oversight(&self, actor: &str, subject: &str, duty: &str) -> bool {
        self.parents
            .get(actor)
            .into_iter()
            .flatten()
            .any(|e| e.id == subject && e.role == Role::Supervising && e.duties.contains(duty))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub issuer: String,
    pub recipient: String,
    pub action: String,
    pub object: String,
    pub fields: Set<String>,
    pub purpose: String,
    pub destination: String,
    pub ceiling: u64,
    pub until: i64,
    pub depth: u8,
}
impl Grant {
    pub fn covers(&self, needed: &Grant, now: i64) -> bool {
        self.issuer == needed.issuer
            && self.recipient == needed.recipient
            && self.action == needed.action
            && self.object == needed.object
            && needed.fields.is_subset(&self.fields)
            && self.purpose == needed.purpose
            && self.destination == needed.destination
            && self.ceiling >= needed.ceiling
            && self.until >= needed.until
            && needed.until > now
            && self.depth >= needed.depth
    }
    pub fn delegates(&self, child: &Grant, now: i64) -> bool {
        if self.recipient != child.issuer || self.depth <= child.depth {
            return false;
        }
        self.covers(
            &Grant {
                issuer: self.issuer.clone(),
                recipient: self.recipient.clone(),
                ..child.clone()
            },
            now,
        )
    }
}
pub fn workflow(
    grants: &[Grant],
    steps: &[Grant],
    approved_transfer: Option<&str>,
    now: i64,
) -> Result<bool> {
    Ok(!steps.is_empty()
        && approved_transfer == Some(digest(&steps)?.as_str())
        && steps
            .iter()
            .all(|step| grants.iter().any(|g| g.covers(step, now))))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Succession {
    pub accepted_by: String,
    pub expires: i64,
    pub revision: u64,
}
/// Conditional consent is scoped to one actor, one authority snapshot and one
/// ownership revision. Keep planned and conditional proposals independent so a
/// planned transfer can race a confirmed departure without deleting the fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Trigger {
    Planned,
    ConfirmedDeparture,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Handoff {
    pub id: String,
    pub actor: String,
    pub owner: String,
    pub successor: String,
    pub revision: u64,
    pub trigger: Trigger,
    pub nominated_at: i64,
    pub expires_at: i64,
    pub accepted_at: Option<i64>,
    pub basis: String,
}
// Only the immutable mapping reference belongs in the journal. Compiled
// code, network clients and transient answers never enter the database.
struct BoundPolicy {
    catalog: Arc<Catalog>,
    evidence: Evidence,
    now: i64,
}

impl std::fmt::Debug for BoundPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("BoundPolicy")
            .field(&self.catalog.digest())
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Authority {
    pub tenant: String,
    pub engine: Engine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mapping: Option<String>,
    #[serde(skip)]
    bound: Option<Arc<BoundPolicy>>,
    pub revision: u64,
    pub minimum: u64,
    pub expires: i64,
    pub graph: Graph,
    pub owners: Map<String, String>,
    pub owner_revision: u64,
    pub humans: Set<String>,
    pub aliases: Map<String, String>,
    pub candidate: Option<Succession>,
    #[serde(default, skip_serializing_if = "Governance::empty")]
    pub(crate) governance: Governance,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(crate) handoffs: Map<Trigger, Handoff>,
    pub suspended: bool,
    pub warehouses: Map<String, Set<String>>,
    pub restrictions: Set<String>,
    pub rights: Map<String, Set<String>>,
    pub reviewers: Set<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_quorum: Option<u8>,
    pub users: Set<String>,
    pub groups: Map<String, Set<String>>,
    pub shared: Set<String>,
    pub personal: bool,
    pub independent: bool,
    pub payer: String,
    pub account: String,
    pub budget: u64,
    pub ceiling: u64,
    pub units: u64,
    pub sources: Map<String, Set<String>>,
    pub revision_of_grants: u64,
    pub mandate: Option<String>,
    pub sponsors: Set<String>,
    pub direct: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<directory::Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) issuer_snapshot: Option<directory::IssuerSnapshot>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(crate) external_grants: Map<String, directory::ExternalGrant>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(crate) oversight: Map<String, oversight::Record>,
}
impl Authority {
    pub fn fixture(f: &Value, engine: Engine) -> Result<Self> {
        let text = |k: &str| {
            f[k].as_str()
                .context("missing fixture identity")
                .map(str::to_owned)
        };
        let number = |k: &str| f[k].as_u64().context("missing fixture limit");
        let mut owners: Map<String, String> = serde_json::from_value(f["serviceOwners"].clone())?;
        owners.insert(text("actor")?, text("owner")?);
        let ana = text("initiator")?;
        let pat = text("sponsor")?;
        let parents: Vec<String> = serde_json::from_value(f["parents"].clone())?;
        let humans = owners
            .values()
            .cloned()
            .chain([
                ana.clone(),
                pat.clone(),
                text("reviewer")?,
                text("successor")?,
                text("member")?,
            ])
            .collect();
        Ok(Self {
            tenant: text("tenant")?,
            engine,
            mapping: None,
            bound: None,
            revision: number("policyRevision")?,
            minimum: number("minimumPolicyRevision")?,
            expires: i64::MAX,
            graph: Graph {
                roots: parents.iter().cloned().collect(),
                parents: Map::from([(
                    text("actor")?,
                    parents
                        .into_iter()
                        .map(|id| Parent {
                            id,
                            role: Role::Restrictive,
                            duties: Set::new(),
                        })
                        .collect(),
                )]),
            },
            owners,
            owner_revision: 1,
            humans,
            aliases: Map::from([(text("initiatorAlias")?, ana.clone())]),
            candidate: None,
            governance: Governance::default(),
            handoffs: Map::new(),
            suspended: false,
            warehouses: serde_json::from_value(f["warehouses"].clone())?,
            restrictions: Set::new(),
            rights: Map::from([
                (
                    ana.clone(),
                    Set::from([
                        "mayInvoke".into(),
                        "representedSubjectMayPerform".into(),
                        "representedSubjectMayDelegate".into(),
                    ]),
                ),
                (text("actor")?, Set::from(["agentMayPerform".into()])),
            ]),
            review_quorum: None,
            reviewers: Set::from([text("reviewer")?, pat.clone()]),
            users: Set::from([ana]),
            groups: serde_json::from_value(f["groups"].clone())?,
            shared: Set::new(),
            personal: false,
            independent: true,
            payer: text("payer")?,
            account: text("providerAccount")?,
            budget: number("budgetMicros")?,
            ceiling: number("maximumMicros")?,
            units: number("quantityLimit")?,
            sources: serde_json::from_value(f["sourceDestinations"].clone())?,
            revision_of_grants: 1,
            mandate: None,
            sponsors: Set::from([pat]),
            direct: true,
            scope: None,
            issuer_snapshot: None,
            external_grants: Map::new(),
            oversight: Map::new(),
        })
    }
    pub fn person<'a>(&'a self, id: &'a str) -> &'a str {
        self.aliases.get(id).map(String::as_str).unwrap_or(id)
    }
    pub fn human(&self, id: &str) -> bool {
        self.humans.contains(self.person(id))
            && id.starts_with("user/")
            && (!self.personal
                || self
                    .governance
                    .enrollment
                    .as_ref()
                    .is_none_or(|e| e.owner() == self.person(id)))
    }
    pub fn accepted(&self, actor: &str) -> bool {
        self.owners.get(actor).is_some_and(|id| self.human(id))
    }
    /// A group path can only be chosen by the explicit mandate handler.
    /// A revoked mandate never silently switches back to personal authority.
    pub fn represented<'a>(&self, subject: &'a str, attempt: &'a str) -> &'a str {
        attempt.strip_prefix("mandate:").unwrap_or(subject)
    }
    pub fn can_invoke(&self, id: &str) -> bool {
        let id = self.person(id);
        self.human(id)
            && self.issuer_role(id, "requester")
            && (self.users.contains(id) || self.shared.iter().any(|g| self.group_member(g, id)))
    }
    pub fn change_ownership(&mut self, actor: &str, owner: &str) -> Result<()> {
        ensure!(
            self.human(owner)
                && self.directory_role(owner, "owner")
                && self.owners.contains_key(actor),
            "unknown actor or unverified owner"
        );
        self.owners.insert(actor.into(), owner.into());
        self.owner_revision += 1;
        self.candidate = None;
        self.handoffs.clear();
        Ok(())
    }
    pub fn departed(&mut self, who: &str, now: i64) -> Result<()> {
        self.humans.remove(who);
        if self.owners.get(SUPPORT).map(String::as_str) == Some(who) {
            if let Some(next) = self.candidate.take().filter(|n| {
                n.expires > now && n.revision == self.owner_revision && self.human(&n.accepted_by)
            }) {
                self.change_ownership(SUPPORT, &next.accepted_by)?;
            } else {
                self.suspended = true;
            }
        }
        Ok(())
    }
    pub fn permit_warehouse(
        &mut self,
        principal: &str,
        warehouse: &str,
        allow: bool,
        revision: u64,
    ) {
        if self.revision >= revision {
            return;
        }
        if revision != self.revision + 1 {
            self.minimum = revision;
            return;
        }
        self.revision = revision;
        let list = self.warehouses.entry(principal.into()).or_default();
        if allow {
            list.insert(warehouse.into());
        } else {
            list.remove(warehouse);
        }
    }
    /// Pin a custom mapping before enrollment. Changing a persisted pin
    /// requires a successful Site::activate_policy review in the same write.
    pub fn configure_catalog(&mut self, catalog: &Catalog) -> Result<()> {
        ensure!(self.mapping.is_none(), "already configured");
        self.pin(catalog)
    }

    pub fn mapping(&self) -> Option<&str> {
        self.mapping.as_deref()
    }

    pub(crate) fn pin(&mut self, catalog: &Catalog) -> Result<()> {
        ensure!(catalog.tenant() == self.tenant, "cross-tenant policy");
        self.bound = None;
        self.mapping = Some(catalog.digest().to_owned());
        Ok(())
    }

    pub(crate) fn bind(
        &mut self,
        catalog: Arc<Catalog>,
        evidence: Evidence,
        now: i64,
    ) -> Result<()> {
        ensure!(
            self.mapping() == Some(catalog.digest()) && catalog.tenant() == self.tenant,
            "unapproved policy mapping"
        );
        self.bound = Some(Arc::new(BoundPolicy {
            catalog,
            evidence,
            now,
        }));
        Ok(())
    }

    pub(crate) fn check_record(&self, input: &Value, now: i64) -> Value {
        match (&self.mapping, &self.bound) {
            (None, None) => self.engine.record(input, self.revision, now),
            (Some(pin), Some(b))
                if pin == b.catalog.digest()
                    && now == b.now
                    && self.tenant == b.catalog.tenant() =>
            {
                Prepared {
                    catalog: &b.catalog,
                    evidence: &b.evidence,
                }
                .record(input, self.revision, now)
            }
            _ => json!({"check":input["context"]["check"],"subject":input["principal"]["id"],
                "mappingDigest":self.mapping,"observedAt":now,"result":Reason::InvalidResult.normalized()}),
        }
    }

    pub fn quorum(&self) -> usize {
        usize::from(self.review_quorum.unwrap_or(1))
    }
    pub fn basis(&self, mode: &str) -> Value {
        let authority = self
            .mapping()
            .map(|pin| json!({"catalogDigest":pin}))
            .unwrap_or_else(|| json!(self.engine));
        let mut basis = json!({"mode":mode,"owners":self.owners,"ownershipRevision":self.owner_revision,
            "parents":self.graph.parents,"grantRevision":self.revision_of_grants,
            "governance":if self.personal {"personal"}else{"organizational"},
            "independent":self.independent,"authority":authority,"grantor":if mode=="service" {STOCK}else{self.customer()},
            "review":"warehouse-manager","audit":"essential"});
        if let Some(n) = self.review_quorum {
            basis["reviewQuorum"] = json!(n);
        }
        if let Some(scope) = &self.scope {
            basis["directoryDigest"] = json!(scope.directory_digest);
            if let Some(pin) = &scope.issuer_registration {
                basis["issuerRegistration"] = json!(pin);
            }
        }
        basis
    }
    pub fn policy_input(
        &self,
        p: &Proposal,
        subject: &str,
        check: &str,
        principal: Value,
        attempt: &str,
    ) -> Value {
        let represented = self.represented(subject, attempt);
        let kind = if attempt.starts_with("mandate:") {
            "group"
        } else {
            "person"
        };
        json!({"version":"v1alpha1","principal":principal,"action":"inventory.reserve@1",
          "resource":{"type":"warehouse","id":format!("warehouse/{}",p.target.warehouse.to_ascii_lowercase()),
           "warehouse":p.target.warehouse,"order":p.target.order,"revision":p.target.revision},
          "context":{"tenant":self.tenant,"check":check,"caller":SUPPORT,"initiator":subject,
          "actingFor":{"type":kind,"id":represented},"workload":attempt,"arguments":p.arguments}})
    }

    pub fn check(
        &self,
        p: &Proposal,
        subject: &str,
        check: &str,
        principal: Value,
        attempt: &str,
    ) -> Value {
        let input = self.policy_input(p, subject, check, principal, attempt);
        self.check_record(&input, self.bound.as_ref().map_or(0, |binding| binding.now))["result"]
            .take()
    }
    pub fn human_check(
        &self,
        p: &Proposal,
        subject: &str,
        actor: &str,
        check: &str,
        valid: bool,
        attempt: &str,
    ) -> bool {
        if !valid || !self.human(actor) {
            return false;
        }
        let rights = vec![check];
        self.check(
            p,
            subject,
            check,
            json!({"type":"human","id":actor,"rights":rights}),
            attempt,
        )["decision"]
            == "allow"
    }
    /// Build the exact checks from coordinator state. An external check can
    /// be prefetched on this snapshot before opening a write transaction.
    pub fn policy_inputs(
        &self,
        p: &Proposal,
        subject: &str,
        sources: &Set<String>,
        attempt: &str,
    ) -> Vec<Value> {
        let mut inputs = Vec::new();
        let manager = self.mandate_manager(p, subject, attempt);
        let service = p.mode() == "service";
        for id in self.graph.restrictive(SUPPORT) {
            if service && id == subject {
                continue;
            }
            let principal = json!({"type":if id.starts_with("user/"){"human"}else{"service"},
                "id":id,"warehouses":self.warehouses.get(&id)});
            inputs.push(self.policy_input(p, subject, "parentWarehouseAccess", principal, attempt));
        }
        for (id, check) in [
            (subject, "mayInvoke"),
            (subject, "representedSubjectMayPerform"),
            (subject, "representedSubjectMayDelegate"),
            (SUPPORT, "agentMayPerform"),
        ] {
            if service && check.starts_with("represented") {
                continue;
            }
            // Represented-party rights come exclusively from the reviewed
            // mandate. Neither the manager's nor the member's private rights
            // are imported into this path.
            let (id, mut rights) = if let Some(manager) = manager
                && check.starts_with("represented")
            {
                (manager, Set::from([check.to_string()]))
            } else {
                (id, self.rights.get(id).cloned().unwrap_or_default())
            };
            if check == "mayInvoke" && self.shared.iter().any(|g| self.group_member(g, id)) {
                rights.insert(check.into());
            }
            inputs.push(self.policy_input(
                p,
                subject,
                check,
                json!({
                    "type":if id==SUPPORT{"agent"}else{"human"},"id":id,"rights":rights
                }),
                attempt,
            ));
        }
        let restricted = self.restrictions.contains(&p.target.warehouse)
            || !self.can_invoke(subject)
            || (!service && !self.direct)
            || !self.in_scope(p)
            || (manager.is_none() && subject != self.customer())
            || (attempt.starts_with("mandate:") && manager.is_none())
            || sources
                .iter()
                .any(|s| !self.sources.get(s).is_some_and(|d| d.contains(INVENTORY)));
        let rights = if restricted { vec!["prohibit"] } else { vec![] };
        inputs.push(self.policy_input(
            p,
            subject,
            "warehouseRestriction",
            json!({"type":"agent","id":SUPPORT,"rights":rights}),
            attempt,
        ));
        inputs
    }

    pub fn check_prepared(&self, input: &Value, now: i64, policy: &Prepared<'_>) -> Value {
        if input["context"]["tenant"] != self.tenant {
            return Reason::InvalidInput.normalized();
        }
        if self.minimum > self.revision || now >= self.expires {
            return Reason::StaleEvidence.normalized();
        }
        policy.record(input, self.revision, now)["result"].take()
    }

    pub fn evaluate(
        &self,
        p: &Proposal,
        subject: &str,
        sources: &Set<String>,
        attempt: &str,
        now: i64,
    ) -> Evaluation {
        self.decide(p, subject, sources, attempt, now, None)
    }

    /// Recompute the full input at issue. A change of catalog, facts, target,
    /// tenant or generation invalidates previously fetched evidence.
    pub fn evaluate_prepared(
        &self,
        p: &Proposal,
        subject: &str,
        sources: &Set<String>,
        attempt: &str,
        now: i64,
        policy: &Prepared<'_>,
    ) -> Evaluation {
        self.decide(p, subject, sources, attempt, now, Some(policy))
    }

    fn decide(
        &self,
        p: &Proposal,
        subject: &str,
        sources: &Set<String>,
        attempt: &str,
        now: i64,
        policy: Option<&Prepared<'_>>,
    ) -> Evaluation {
        let service = p.mode() == "service";
        let parents = self.graph.restrictive(SUPPORT);
        let active = !self.suspended
            && !self.governance_due(now)
            && self.delegators_valid()
            && self.graph.validate(SUPPORT).is_ok()
            && parents.contains(STOCK)
            && (if attempt.starts_with("mandate:") {
                self.mandate_manager(p, subject, attempt).is_some()
            } else {
                service || parents.contains(subject)
            })
            && [SUPPORT, INVENTORY, STOCK].iter().all(|a| self.accepted(a))
            && parents.iter().all(|id| self.human(id) || self.accepted(id));
        let mut records = Vec::new();
        for input in self.policy_inputs(p, subject, sources, attempt) {
            let record = match policy {
                Some(prepared) => prepared.record(&input, self.revision, now),
                None => self.check_record(&input, now),
            };
            // An all-allow provider cannot manufacture a grant, remove a
            // source restriction or widen the catalog's object boundary.
            if record["result"]["decision"] == "allow"
                && let Some(rights) = input["principal"]["rights"].as_array()
            {
                let name = &input["context"]["check"];
                let blocked = if name == "warehouseRestriction" {
                    !rights.is_empty()
                } else {
                    !rights.contains(name)
                };
                if blocked {
                    records.push(
                        json!({"subject":input["principal"]["id"],"check":"localBoundary",
                        "revision":self.revision,"authority":"coordinator","observedAt":now,
                        "result":Reason::Prohibited.normalized()}),
                    );
                }
            }
            records.push(record);
        }
        if self.minimum > self.revision || now >= self.expires {
            records.push(json!({"subject":SUPPORT,"check":"freshness","authority":"coordinator",
                "revision":self.revision,"observedAt":now,"result":Reason::StaleEvidence.normalized()}));
        }
        let results: Vec<_> = records.iter().map(|r| r["result"].clone()).collect();
        let result = combine(&results);
        let may_request = active
            && self.scope.is_none()
            && !attempt.starts_with("mandate:")
            && !self.personal
            && !service
            && p.target.warehouse == "East"
            && result["reason"] == "missing_grant"
            && records
                .iter()
                .filter(|r| r["result"]["decision"] != "allow")
                .all(|r| r["subject"] == STOCK && r["check"] == "parentWarehouseAccess");
        Evaluation {
            active,
            result,
            may_request,
            records,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evaluation {
    pub active: bool,
    pub result: Value,
    pub may_request: bool,
    pub records: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_cycles_or_implicit_roots() {
        let mut graph = Graph::default();
        for i in 0..6 {
            graph.parents.insert(
                i.to_string(),
                vec![serde_json::from_value(json!({"id":(i+1).to_string()})).unwrap()],
            );
        }
        assert!(graph.validate("0").is_err());
        graph.roots.insert("6".into());
        graph.validate("0").unwrap();
        for i in 0..6 {
            graph.parents.insert(
                "6".into(),
                vec![Parent {
                    id: i.to_string(),
                    role: Role::Supervising,
                    duties: Set::new(),
                }],
            );
            assert!(graph.validate("0").is_err());
        }
    }
    #[test]
    fn grants_narrow_and_cannot_be_spliced() {
        let g = Grant {
            issuer: "a".into(),
            recipient: "b".into(),
            action: "read".into(),
            object: "src".into(),
            fields: Set::from(["file".into()]),
            purpose: "review".into(),
            destination: "work".into(),
            ceiling: 10,
            until: 20,
            depth: 1,
        };
        let mut child = Grant {
            issuer: "b".into(),
            recipient: "c".into(),
            depth: 0,
            ..g.clone()
        };
        assert!(g.delegates(&child, 1));
        child.ceiling += 1;
        assert!(!g.delegates(&child, 1));
        let g2 = Grant {
            action: "test".into(),
            object: "tests".into(),
            ..g.clone()
        };
        let steps = [Grant {
            object: "tests".into(),
            ..g.clone()
        }];
        assert!(!workflow(&[g, g2], &steps, Some(&digest(&steps).unwrap()), 1).unwrap());
    }

    #[test]
    fn removing_warehouse_rights_never_expands_ordinary_access() -> Result<()> {
        // Generate all 8 DAGs over three additional restrictive ancestors
        // and independently toggle each grant. The stock path stays live.
        let fixture = &serde_json::from_str::<Value>(crate::contract::CASES)?["fixture"];
        let proposal: Proposal = serde_json::from_value(json!({
            "requestKey":"trial","action":fixture["action"],"arguments":fixture["arguments"],
            "target":fixture["target"],"purpose":fixture["purpose"]
        }))?;
        let ids = ["user/sam", "user/jo", "user/ren"];
        for edges in 0..8 {
            let mut a = Authority::fixture(fixture, Engine::Cel)?;
            for (i, id) in ids.iter().enumerate() {
                a.graph.roots.insert(id.to_string());
                let source = if edges & (1 << i) != 0 {
                    STOCK
                } else {
                    SUPPORT
                };
                a.graph
                    .parents
                    .entry(source.to_owned())
                    .or_default()
                    .push(Parent {
                        id: id.to_string(),
                        role: Role::Restrictive,
                        duties: Set::new(),
                    });
            }
            let mut allowed = [false; 8];
            for (mask, result) in allowed.iter_mut().enumerate() {
                for (i, id) in ids.iter().enumerate() {
                    let rights = a.warehouses.entry(id.to_string()).or_default();
                    rights.clear();
                    if mask & (1 << i) != 0 {
                        rights.insert("West".to_string());
                    }
                }
                let d = a.evaluate(&proposal, "user/ana", &Set::new(), "pod/p7", 1);
                assert!(d.active);
                *result = d.result["decision"] == "allow";
                assert_eq!(*result, mask == 7);
            }
            for mask in 0..8 {
                for bit in 0..3 {
                    assert!(allowed[mask] || !allowed[mask & !(1 << bit)]);
                }
            }
        }
        Ok(())
    }
}
