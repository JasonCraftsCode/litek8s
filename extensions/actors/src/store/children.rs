//! Durable reservations for bounded child identities. All operations run in
//! Journal::write, including the final capacity test and payer reservation.
//! No child is enrolled as an executor, reviewer or inventory principal.
//! Template acceptance and independent review never add missing rights.
use super::*;
use crate::domain::STOCK;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Template {
    pub revision: i64,
    pub expires: i64,
    pub max_lifetime_secs: i64,
    pub max_depth: u32,
    pub max_descendants: u32,
    pub max_live: u32,
    pub compute_ms: i64,
    pub micros: i64,
    #[serde(default)]
    pub prompts: Set<String>,
    #[serde(default)]
    pub models: Set<String>,
    #[serde(default)]
    pub tools: Set<String>,
    #[serde(default)]
    pub persistent: bool,
    #[serde(default)]
    pub onward: bool,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub retire: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Allocation {
    pub expires: i64,
    pub compute_ms: i64,
    pub micros: i64,
    #[serde(default)]
    pub prompt_digest: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Set<String>,
    #[serde(default)]
    pub persistent: bool,
    #[serde(default)]
    pub onward: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Command {
    Create(Allocation),
    Replace(String),
    Retire(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Reserved(String),
    Retired,
    CapacityDenied,
}

#[derive(Serialize, Deserialize)]
struct Accepted {
    template: Template,
    owner: String,
    basis: String,
    generation: i64,
}

#[derive(Serialize, Deserialize)]
struct Instance {
    // Identity changes on replacement. The original budget lineage does not.
    lineage: String,
    ancestors: Vec<String>,
    parent: String,
    depth: u32,
    allocation: Allocation,
    template_digest: String,
}

fn bounded(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
}

impl Site<'_> {
    fn child_right(&self, right: &str) -> Result<()> {
        ensure!(
            self.a
                .rights
                .get(SUPPORT)
                .is_some_and(|rights| rights.contains(right)),
            "missing {right}"
        );
        Ok(())
    }

    fn child_basis(&self) -> Result<String> {
        let a = &self.a;
        ensure!(
            !self.locked
                && !a.suspended
                && self.now < a.expires
                && a.revision >= a.minimum
                && a.accepted(SUPPORT)
                && a.accepted(STOCK),
            "inactive child authority"
        );
        a.graph.validate(SUPPORT)?;
        let parents = a.graph.restrictive(SUPPORT);
        ensure!(
            parents.contains(STOCK) && parents.iter().all(|p| a.human(p) || a.accepted(p)),
            "parent authority missing"
        );
        digest(&(
            "child-template@1",
            &a.tenant,
            a.basis("delegated"),
            a.revision,
            &a.rights,
            &a.payer,
            a.budget,
            a.expires,
        ))
    }

    fn latest_template(&self) -> Result<Option<Accepted>> {
        let raw:Option<String>=self.db.query_row("SELECT body FROM child_templates WHERE tenant=?1 AND root=?2 ORDER BY revision DESC LIMIT 1",
            params![self.a.tenant,SUPPORT],|r|r.get(0)).optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }

    /// Fresh, authenticated acceptance by the human owner of the root.
    /// New revisions suspend superseded identities. Aggregate consumption
    /// is keyed to the root, never to the template or deployment generation.
    pub fn accept_child_template(&self, caller: &Caller, template: Template) -> Result<String> {
        let basis = self.child_basis()?;
        let owner = self.a.owners[SUPPORT].clone();
        ensure!(
            caller.tenant == self.a.tenant
                && caller.role == "owner"
                && caller.fresh
                && self.a.human(&caller.subject)
                && self.a.person(&caller.subject) == owner,
            "owner acceptance required"
        );
        ensure!(
            template.revision > 0
                && template.expires > self.now
                && template.expires <= self.a.expires
                && template.max_lifetime_secs > 0
                && template.max_depth > 0
                && template.max_depth <= 32
                && template.max_live > 0
                && template.max_live <= template.max_descendants
                && template.compute_ms > 0
                && template.micros >= 0
                && u64::try_from(template.micros)? <= self.a.budget
                && template
                    .prompts
                    .iter()
                    .all(|p| p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()))
                && template
                    .models
                    .iter()
                    .chain(&template.tools)
                    .all(|id| bounded(id)),
            "invalid child limits"
        );
        self.child_right("child.create")?;
        self.child_right("child.allocate")?;
        for (selected, right) in [
            (template.onward, "child.delegate"),
            (template.persistent, "child.persist"),
            (template.replace, "child.replace"),
            (template.retire, "child.retire"),
            (!template.models.is_empty(), "child.model"),
            (!template.prompts.is_empty(), "child.prompt"),
            (!template.tools.is_empty(), "child.tools"),
        ] {
            if selected {
                self.child_right(right)?;
            }
        }
        let accepted = Accepted {
            owner,
            basis,
            template,
            generation: self.generation,
        };
        let pin = digest(&accepted)?;
        let revision = accepted.template.revision;
        let previous = self.latest_template()?;
        if let Some(old) = &previous
            && digest(old)? == pin
        {
            return Ok(pin);
        }
        ensure!(
            previous
                .map_or(0, |old| old.template.revision)
                .checked_add(1)
                == Some(revision),
            "child template revision conflict"
        );
        self.db.execute(
            "INSERT INTO child_templates VALUES(?1,?2,?3,?4)",
            params![
                self.a.tenant,
                SUPPORT,
                revision,
                serde_json::to_string(&accepted)?
            ],
        )?;
        self.event(
            "childTemplateAccepted",
            json!({"owner":accepted.owner,"revision":revision,"templateDigest":pin}),
        )?;
        Ok(pin)
    }

    fn current_template(&self) -> Result<Accepted> {
        let accepted = self
            .latest_template()?
            .context("no accepted child template")?;
        ensure!(
            accepted.generation == self.generation
                && accepted.basis == self.child_basis()?
                && self.a.owners[SUPPORT] == accepted.owner
                && accepted.template.expires > self.now,
            "stale child template"
        );
        Ok(accepted)
    }

    /// Show the exact terms to the assigned owner or eligible reviewer.
    /// This projection does not grant access to earlier templates or children.
    pub(crate) fn child_template_view(&self, caller: &Caller) -> Result<Value> {
        let accepted = self.current_template()?;
        let who = self.a.person(&caller.subject);
        ensure!(
            caller.tenant == self.a.tenant
                && self.a.human(who)
                && match caller.role.as_str() {
                    "owner" => who == accepted.owner,
                    "reviewer" => self.a.reviewers.contains(who) && who != accepted.owner,
                    _ => false,
                },
            "template access denied"
        );
        Ok(
            json!({"template":accepted.template,"owner":accepted.owner,"digest":digest(&accepted)?,
            "payer":self.a.payer,"ownershipRevision":self.a.owner_revision,
            "actor":SUPPORT,"executionGranted":false}),
        )
    }

    /// Bounded templates require independent review. Only the exact owner-
    /// accepted digest is eligible. The reviewer cannot change the template.
    pub fn review_child_template(&self, caller: &Caller, pin: &str) -> Result<()> {
        let accepted = self.current_template()?;
        let who = self.a.person(&caller.subject);
        ensure!(
            caller.tenant == self.a.tenant
                && caller.role == "reviewer"
                && caller.fresh
                && self.a.human(who)
                && who != accepted.owner
                && self.a.reviewers.contains(who)
                && pin == digest(&accepted)?,
            "child review denied"
        );
        let changed = self.db.execute(
            "INSERT OR IGNORE INTO child_actions VALUES(?1,?2,'review',?3,?3,?4)",
            params![self.a.tenant, SUPPORT, pin, who],
        )?;
        if changed == 1 {
            self.event(
                "childTemplateReviewed",
                json!({"reviewer":who,"templateDigest":pin}),
            )?;
        }
        Ok(())
    }

    fn reviewed(&self) -> Result<(Template, String)> {
        let accepted = self.current_template()?;
        let pin = digest(&accepted)?;
        let reviewer:String=self.db.query_row("SELECT result FROM child_actions WHERE tenant=?1 AND caller=?2 AND scope='review' AND request_key=?3",
            params![self.a.tenant,SUPPORT,pin],|r|r.get(0)).context("unreviewed child template")?;
        ensure!(
            reviewer != accepted.owner
                && self.a.reviewers.contains(&reviewer)
                && self.a.human(&reviewer),
            "reviewer revoked"
        );
        Ok((accepted.template, pin))
    }

    fn live_child(&self, id: &str, pin: &str) -> Result<Instance> {
        let raw:String=self.db.query_row("SELECT body FROM child_instances WHERE tenant=?1 AND root=?2 AND id=?3 AND retired=0 AND expires>?4",
            params![self.a.tenant,SUPPORT,id,self.now],|r|r.get(0)).context("inactive child")?;
        let child: Instance = serde_json::from_str(&raw)?;
        ensure!(child.template_digest == pin, "superseded child");
        Ok(child)
    }

    /// A live reservation conveys no authority to use a provider or workload.
    pub fn child_reservation_live(&self, caller: &Caller) -> Result<bool> {
        ensure!(
            caller.tenant == self.a.tenant && caller.role == "service",
            "wrong caller"
        );
        let (_, pin) = self.reviewed()?;
        self.live_child(&caller.subject, &pin)?;
        Ok(true)
    }

    fn fence_tree(&self, id: &str) -> Result<()> {
        self.db.execute("WITH RECURSIVE tree(id) AS (
            SELECT ?2 UNION SELECT c.id FROM child_instances c JOIN tree t ON c.parent=t.id WHERE c.tenant=?1)
            UPDATE child_instances SET retired=1 WHERE tenant=?1 AND id IN tree",params![self.a.tenant,id])?;
        Ok(())
    }

    fn allocate(
        &self,
        parent: &str,
        template: &Template,
        pin: &str,
        key: &str,
        command: &Command,
    ) -> Result<Outcome> {
        let ancestor = if parent == SUPPORT {
            None
        } else {
            let p = self.live_child(parent, pin)?;
            ensure!(
                template.onward && p.allocation.onward,
                "onward delegation denied"
            );
            self.child_right("child.delegate")?;
            Some(p)
        };
        let (allocation, previous, lineage) = match command {
            Command::Create(spec) => (spec.clone(), None, None),
            Command::Replace(id) | Command::Retire(id) => {
                let prior = self.live_child(id, pin)?;
                ensure!(prior.parent == parent, "wrong parent");
                if matches!(command, Command::Retire(_)) {
                    ensure!(template.retire, "retirement denied");
                    self.child_right("child.retire")?;
                    self.fence_tree(id)?;
                    return Ok(Outcome::Retired);
                }
                ensure!(template.replace, "replacement denied");
                self.child_right("child.replace")?;
                (prior.allocation, Some(id), Some(prior.lineage))
            }
        };
        self.child_right("child.create")?;
        self.child_right("child.allocate")?;
        let depth = ancestor.as_ref().map_or(1, |p| p.depth + 1);
        let spec = &allocation;
        ensure!(
            depth <= template.max_depth
                && spec.expires > self.now
                && spec.expires <= template.expires
                && spec
                    .expires
                    .checked_sub(self.now)
                    .is_some_and(|d| d <= template.max_lifetime_secs)
                && spec.compute_ms > 0
                && spec.micros >= 0
                && (!spec.onward || template.onward && depth < template.max_depth)
                && (!spec.persistent || template.persistent)
                && spec
                    .prompt_digest
                    .as_ref()
                    .is_none_or(|id| template.prompts.contains(id))
                && spec
                    .model
                    .as_ref()
                    .is_none_or(|id| template.models.contains(id))
                && spec.tools.is_subset(&template.tools),
            "outside child template"
        );
        let mut ancestors = vec![];
        if let Some(p) = ancestor {
            ancestors = p.ancestors;
            ancestors.push(p.lineage);
            let bounds = p.allocation;
            ensure!(
                spec.expires <= bounds.expires
                    && spec.compute_ms <= bounds.compute_ms
                    && spec.micros <= bounds.micros
                    && (!spec.persistent || bounds.persistent)
                    && spec.tools.is_subset(&bounds.tools)
                    && (spec.model.is_none() || spec.model == bounds.model)
                    && (spec.prompt_digest.is_none() || spec.prompt_digest == bounds.prompt_digest),
                "wider than parent"
            );
        }
        // Count outstanding reservations and final usage across all branches,
        // including siblings of a retired or replaced intermediate actor.
        for lineage in &ancestors {
            let raw: String = self.db.query_row(
                "SELECT body FROM child_instances WHERE tenant=?1 AND root=?2 AND id=?3",
                params![self.a.tenant, SUPPORT, lineage],
                |r| r.get(0),
            )?;
            let bounds = serde_json::from_str::<Instance>(&raw)?.allocation;
            let (compute, money): (i64, i64) = self.db.query_row(
                "SELECT coalesce(sum(compute_ms),0),coalesce(sum(micros),0)
                 FROM child_instances WHERE tenant=?1 AND root=?2
                 AND ?3 IN (SELECT value FROM json_each(body,'$.ancestors'))",
                params![self.a.tenant, SUPPORT, lineage],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if compute
                .checked_add(spec.compute_ms)
                .is_none_or(|n| n > bounds.compute_ms)
                || money
                    .checked_add(spec.micros)
                    .is_none_or(|n| n > bounds.micros)
            {
                return Ok(Outcome::CapacityDenied);
            }
        }
        let (total,live,compute,money):(u32,u32,i64,i64)=self.db.query_row(
            "SELECT count(*),coalesce(sum(retired=0 AND expires>?3),0),coalesce(sum(compute_ms),0),coalesce(sum(micros),0)
             FROM child_instances WHERE tenant=?1 AND root=?2",params![self.a.tenant,SUPPORT,self.now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let committed: i64 = self.db.query_row(
            "SELECT coalesce(sum(held+spent),0) FROM balances WHERE tenant=?1 AND payer=?2",
            params![self.a.tenant, self.a.payer],
            |r| r.get(0),
        )?;
        if total >= template.max_descendants
            || live - u32::from(previous.is_some()) >= template.max_live
            || compute
                .checked_add(spec.compute_ms)
                .is_none_or(|v| v > template.compute_ms)
            || money
                .checked_add(spec.micros)
                .is_none_or(|v| v > template.micros)
            || u64::try_from(committed)?
                .checked_add(u64::try_from(spec.micros)?)
                .is_none_or(|v| v > self.a.budget)
        {
            return Ok(Outcome::CapacityDenied);
        }
        let id = format!(
            "child/{}",
            digest(&(&self.a.tenant, parent, pin, key, command))?
        );
        let child = Instance {
            lineage: lineage.unwrap_or_else(|| id.clone()),
            ancestors,
            parent: parent.into(),
            depth,
            allocation,
            template_digest: pin.into(),
        };
        if let Some(old) = previous {
            self.fence_tree(old)?;
        }
        self.db.execute(
            "INSERT INTO child_instances VALUES(?1,?2,?3,?4,?5,?6,0,?7,?8,?9)",
            params![
                self.a.tenant,
                id,
                SUPPORT,
                parent,
                template.revision,
                child.allocation.expires,
                child.allocation.compute_ms,
                child.allocation.micros,
                serde_json::to_string(&child)?
            ],
        )?;
        self.db.execute(
            "INSERT INTO balances VALUES(?1,?2,?3,'','',?4,0,0,0,0)",
            params![self.a.tenant, id, self.a.payer, child.allocation.micros],
        )?;
        // Propagate every source restriction, without authorizing any read.
        for origin in [Some(parent), previous.map(String::as_str)]
            .into_iter()
            .flatten()
        {
            self.db.execute("INSERT OR IGNORE INTO sources SELECT tenant,?3,source FROM sources WHERE tenant=?1 AND attempt=?2",
                params![self.a.tenant,origin,id])?;
        }
        Ok(Outcome::Reserved(id))
    }

    /// Cross-check the latest audited charge with its independent payer row.
    /// Recovery must not release a reservation if either row disappears.
    pub(super) fn child_accounting(&self, id: &str) -> Result<Value> {
        let (compute, micros, held, spent, payer): (i64, i64, i64, i64, String) = self
            .db
            .query_row(
                "SELECT c.compute_ms,c.micros,b.held,b.spent,b.payer
             FROM child_instances c JOIN balances b ON b.tenant=c.tenant AND b.op=c.id
             WHERE c.tenant=?1 AND c.id=?2 AND b.issued=0 AND b.units=0 AND b.settled=0",
                params![self.a.tenant, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .context("missing child ledger")?;
        ensure!(
            held.checked_add(spent) == Some(micros),
            "child ledger mismatch"
        );
        Ok(
            json!({"child":id,"computeMs":compute,"heldMicros":held,"spentMicros":spent,"payer":payer}),
        )
    }

    /// The authenticated parent determines the subtree. Commit capacity
    /// denials too, so retrying a lost response cannot acquire a later slot.
    pub fn child_command(
        &self,
        caller: &Caller,
        revision: i64,
        key: &str,
        command: &Command,
    ) -> Result<Outcome> {
        ensure!(
            caller.tenant == self.a.tenant && caller.role == "service" && bounded(key),
            "wrong child caller"
        );
        let (template, pin) = self.reviewed()?;
        ensure!(template.revision == revision, "stale template");
        let parent = &caller.subject;
        if parent != SUPPORT {
            self.live_child(parent, &pin)?;
        }
        let scope = match command {
            Command::Create(_) => "create",
            Command::Replace(_) => "replace",
            Command::Retire(_) => "retire",
        };
        let request = digest(&(revision, &pin, command))?;
        let old:Option<(String,String)>=self.db.query_row(
            "SELECT digest,result FROM child_actions WHERE tenant=?1 AND caller=?2 AND scope=?3 AND request_key=?4",
            params![self.a.tenant,parent,scope,key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((prior, outcome)) = old {
            ensure!(prior == request, "child key conflict");
            return Ok(serde_json::from_str(&outcome)?);
        }
        let outcome = self.allocate(parent, &template, &pin, key, command)?;
        self.db.execute(
            "INSERT INTO child_actions VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                self.a.tenant,
                parent,
                scope,
                key,
                request,
                serde_json::to_string(&outcome)?
            ],
        )?;
        let accounting = match &outcome {
            Outcome::Reserved(id) => self.child_accounting(id)?,
            _ => Value::Null,
        };
        self.event(
            "childLifecycle",
            json!({"parent":parent,"revision":revision,"method":scope,"requestDigest":request,
            "templateDigest":pin,"keyDigest":digest(&key)?,"outcome":outcome,"childAccounting":accounting}),
        )?;
        Ok(outcome)
    }
}

impl Site<'_> {
    /// Reconciliation is available after revocation. Accept only a verified
    /// terminal usage report from the independent recovery role. Uncertain
    /// outcomes retain their original reservation without an expiry refund.
    pub fn settle_child(
        &self,
        caller: &Caller,
        id: &str,
        receipt: &str,
        compute_ms: i64,
        micros: i64,
    ) -> Result<bool> {
        let tenant = &self.a.tenant;
        ensure!(
            caller.tenant == *tenant
                && caller.role == "recovery"
                && bounded(receipt)
                && compute_ms >= 0
                && micros >= 0,
            "unverified child receipt"
        );
        let fingerprint = digest(&(tenant, id, receipt, compute_ms, micros))?;
        let prior:Option<String>=self.db.query_row(
            "SELECT digest FROM child_actions WHERE tenant=?1 AND scope='settle' AND (result=?2 OR request_key=?3)",
            params![tenant,id,receipt],|r|r.get(0)).optional()?;
        if let Some(prior) = prior {
            ensure!(prior == fingerprint, "conflicting child receipt");
            return Ok(false);
        }
        let (reserved_ms,held):(i64,i64)=self.db.query_row(
            "SELECT compute_ms,micros FROM child_instances WHERE tenant=?1 AND id=?2 AND (retired OR expires<=?3)",
            params![tenant,id,self.now],|r|Ok((r.get(0)?,r.get(1)?))).context("child not retired")?;
        ensure!(
            compute_ms <= reserved_ms && micros <= held,
            "usage exceeds child hold"
        );
        ensure!(self.db.execute("UPDATE balances SET held=0,spent=?3 WHERE tenant=?1 AND op=?2 AND held=?4 AND spent=0",
            params![tenant,id,micros,held])?==1,"missing child hold");
        self.db.execute(
            "UPDATE child_instances SET compute_ms=?3,micros=?4 WHERE tenant=?1 AND id=?2",
            params![tenant, id, compute_ms, micros],
        )?;
        self.db.execute(
            "INSERT INTO child_actions VALUES(?1,?2,'settle',?3,?4,?5)",
            params![tenant, SUPPORT, receipt, fingerprint, id],
        )?;
        self.event(
            "childSettled",
            json!({"child":id,"verifier":caller.subject,"receiptDigest":fingerprint,
            "computeMs":compute_ms,"spentMicros":micros,"childAccounting":self.child_accounting(id)?}),
        )?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contract::CASES, policy::Engine};
    use std::sync::{Arc, Barrier};

    const TENANT: &str = "shop-8";
    fn caller(role: &str, id: &str) -> Caller {
        Caller {
            tenant: TENANT.into(),
            subject: id.into(),
            role: role.into(),
            fresh: true,
        }
    }
    fn root() -> Caller {
        caller("service", SUPPORT)
    }
    fn owner() -> Caller {
        caller("owner", "user/mira")
    }
    fn reviewer() -> Caller {
        caller("reviewer", "user/lee")
    }
    fn recovery() -> Caller {
        caller("recovery", "custodian")
    }
    fn template() -> Template {
        Template {
            revision: 1,
            expires: 300,
            max_lifetime_secs: 100,
            max_depth: 2,
            max_descendants: 5,
            max_live: 2,
            compute_ms: 500,
            micros: 100,
            prompts: Set::new(),
            models: Set::from(["code-review".into()]),
            tools: Set::from(["read".into()]),
            persistent: true,
            onward: true,
            replace: true,
            retire: true,
        }
    }
    fn spec() -> Allocation {
        Allocation {
            expires: 180,
            compute_ms: 100,
            micros: 20,
            prompt_digest: None,
            model: None,
            tools: Set::new(),
            persistent: false,
            onward: false,
        }
    }
    fn create() -> Command {
        Command::Create(spec())
    }
    fn reserved(out: Outcome) -> Result<String> {
        let Outcome::Reserved(id) = out else {
            anyhow::bail!("expected reservation")
        };
        Ok(id)
    }
    fn enroll(path: &Path) -> Result<Journal> {
        let journal = Journal::open(path)?;
        let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
        let mut a = Authority::fixture(f, Engine::Cel)?;
        for right in [
            "create", "allocate", "replace", "retire", "tools", "model", "delegate", "persist",
        ] {
            a.rights
                .get_mut(SUPPORT)
                .unwrap()
                .insert(format!("child.{right}"));
        }
        journal.enroll(&a)?;
        Ok(journal)
    }
    fn publish(journal: &mut Journal, t: Template) -> Result<()> {
        let pin = journal.write(TENANT, 100, |s| s.accept_child_template(&owner(), t))?;
        journal.write(TENANT, 100, |s| s.review_child_template(&reviewer(), &pin))
    }

    #[test]
    fn recovery_rejects_missing_or_changed_child_balances() -> Result<()> {
        use crate::{inventory::Inventory, store::recovery::Custody};
        use ed25519_dalek::SigningKey;
        for damage in [
            "",
            "DELETE FROM balances",
            "UPDATE balances SET held=1",
            "DELETE FROM child_instances",
        ] {
            let dir = tempfile::tempdir()?;
            let mut src = enroll(&dir.path().join("live"))?;
            let mut backup = enroll(&dir.path().join("backup"))?;
            let inventory = Inventory::open(&dir.path().join("inventory"))?;
            let mut custody = Custody::open(&dir.path().join("custody"))?;
            let key = SigningKey::from_bytes(&[17; 32]);
            publish(&mut src, template())?;
            let (live, id) = src.write(TENANT, 102, |s| {
                let id = reserved(s.child_command(&root(), 1, "first", &create())?)?;
                let other = reserved(s.child_command(&root(), 1, "next", &create())?)?;
                s.child_command(&root(), 1, "retire", &Command::Retire(other.clone()))?;
                assert!(s.settle_child(&recovery(), &other, "terminal", 10, 5)?);
                Ok((s.a.clone(), id))
            })?;
            src.db.execute_batch(damage)?;
            custody.seal(&mut src, TENANT, 103, &inventory, &key)?;
            let result = custody.recover(
                &mut backup,
                TENANT,
                104,
                &inventory,
                &key.verifying_key(),
                &live,
            );
            if damage.is_empty() {
                result?;
                backup.write(TENANT, 105, |s| {
                    assert_eq!(s.child_accounting(&id)?["heldMicros"], 20);
                    assert!(s.child_reservation_live(&caller("service", &id)).is_err());
                    Ok(())
                })?;
            } else {
                assert!(result.is_err());
                assert!(backup.write(TENANT, 105, |s| Ok(s.locked))?);
            }
        }
        Ok(())
    }

    #[test]
    fn template_requires_fresh_bound_humans_and_exact_checks() -> Result<()> {
        let mut db = enroll(Path::new(":memory:"))?;
        db.write(TENANT, 100, |s| {
            for invalid in [
                root(),
                caller("owner", "user/lee"),
                Caller {
                    fresh: false,
                    ..owner()
                },
                Caller {
                    tenant: "other".into(),
                    ..owner()
                },
            ] {
                assert!(s.accept_child_template(&invalid, template()).is_err());
            }
            let pin = s.accept_child_template(&owner(), template())?;
            assert_eq!(pin, s.accept_child_template(&owner(), template())?);
            assert!(
                s.accept_child_template(
                    &owner(),
                    Template {
                        max_live: 5,
                        ..template()
                    }
                )
                .is_err()
            );
            assert!(s.child_command(&root(), 1, "k", &create()).is_err());
            assert!(s.review_child_template(&reviewer(), "other").is_err());
            assert!(s.review_child_template(&owner(), &pin).is_err());
            s.review_child_template(&reviewer(), &pin)?;
            for invalid in [
                owner(),
                caller("requester", "user/ana"),
                caller("service", "agent/other"),
                Caller {
                    tenant: "other".into(),
                    ..root()
                },
            ] {
                assert!(s.child_command(&invalid, 1, "k", &create()).is_err());
            }
            for invalid in [
                Allocation {
                    expires: 201,
                    ..spec()
                },
                Allocation {
                    tools: Set::from(["push".into()]),
                    ..spec()
                },
                Allocation {
                    model: Some("other".into()),
                    ..spec()
                },
                Allocation {
                    prompt_digest: Some("f".repeat(64)),
                    ..spec()
                },
                Allocation {
                    compute_ms: -1,
                    ..spec()
                },
            ] {
                assert!(
                    s.child_command(&root(), 1, "k", &Command::Create(invalid))
                        .is_err()
                );
            }
            assert!(s.child_command(&root(), 2, "k", &create()).is_err());
            let child = reserved(s.child_command(&root(), 1, "k", &create())?)?;
            assert!(!s.a.users.contains(&child) && !s.a.rights.contains_key(&child));
            assert!(
                s.child_command(&caller("service", &child), 1, "next", &create())
                    .is_err()
            );
            Ok(())
        })
    }

    #[test]
    fn nested_replacement_fences_old_tree_and_keeps_charges() -> Result<()> {
        let mut db = enroll(Path::new(":memory:"))?;
        publish(
            &mut db,
            Template {
                max_descendants: 3,
                ..template()
            },
        )?;
        db.write(TENANT, 101, |s| {
            s.read(SUPPORT, "forecast", SUPPORT)?;
            let start = Command::Create(Allocation {
                onward: true,
                persistent: true,
                ..spec()
            });
            let first = reserved(s.child_command(&root(), 1, "first", &start)?)?;
            let actor = caller("service", &first);
            let wider = Command::Create(Allocation {
                tools: Set::from(["read".into()]),
                ..spec()
            });
            assert!(s.child_command(&actor, 1, "wider", &wider).is_err());
            assert!(s.child_command(&actor, 1, "deep", &start).is_err());
            let second = reserved(s.child_command(&actor, 1, "second", &create())?)?;
            assert_eq!(s.sources(&second)?, s.sources(SUPPORT)?);
            assert!(
                s.child_command(&root(), 1, "retire", &Command::Retire(second.clone()))
                    .is_err()
            );
            let replace = Command::Replace(first.clone());
            let new = reserved(s.child_command(&root(), 1, "replace", &replace)?)?;
            assert_eq!(
                reserved(s.child_command(&root(), 1, "replace", &replace)?)?,
                new
            );
            assert_ne!(new, first);
            for fenced in [&first, &second] {
                assert!(
                    s.child_reservation_live(&caller("service", fenced))
                        .is_err()
                );
                assert_eq!(s.balance(fenced)?["heldMicros"], 20);
            }
            assert!(s.child_reservation_live(&caller("service", &new))?);
            assert_eq!(
                s.child_command(&root(), 1, "more", &create())?,
                Outcome::CapacityDenied
            );
            assert_eq!(
                s.child_command(&root(), 1, "retire", &Command::Retire(new))?,
                Outcome::Retired
            );
            assert_eq!(
                s.child_command(&root(), 1, "still-full", &create())?,
                Outcome::CapacityDenied
            );
            assert!(s.settle_child(&actor, &first, "receipt", 50, 7).is_err());
            assert!(s.settle_child(&recovery(), &first, "receipt", 50, 7)?);
            assert!(!s.settle_child(&recovery(), &first, "receipt", 50, 7)?);
            assert!(
                s.settle_child(&recovery(), &second, "receipt", 50, 7)
                    .is_err()
            );
            assert_eq!(s.balance(&first)?["spentMicros"], 7);
            Ok(())
        })
    }

    #[test]
    fn final_slot_race_and_losing_key_survive_restart() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let mut db = enroll(file.path())?;
        publish(
            &mut db,
            Template {
                max_live: 1,
                ..template()
            },
        )?;
        drop(db);
        let gate = Arc::new(Barrier::new(2));
        let jobs = ["a", "b"].map(|key| {
            let mut db = Journal::open(file.path()).unwrap();
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                db.write(TENANT, 101, |s| s.child_command(&root(), 1, key, &create()))
                    .map(|out| (key, out))
            })
        });
        let results = jobs
            .into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Result<Vec<_>>>()?;
        let winner = results
            .iter()
            .find(|(_, o)| matches!(o, Outcome::Reserved(_)))
            .context("missing winner")?;
        let loser = results
            .iter()
            .find(|(_, o)| *o == Outcome::CapacityDenied)
            .context("missing loser")?;
        let mut db = Journal::open(file.path())?;
        db.write(TENANT, 102, |s| {
            let id = reserved(winner.1.clone())?;
            assert_eq!(s.child_command(&root(), 1, winner.0, &create())?, winner.1);
            assert!(
                s.child_command(
                    &root(),
                    1,
                    winner.0,
                    &Command::Create(Allocation {
                        micros: 19,
                        ..spec()
                    })
                )
                .is_err()
            );
            s.child_command(&root(), 1, "stop", &Command::Retire(id))?;
            assert_eq!(
                s.child_command(&root(), 1, loser.0, &create())?,
                Outcome::CapacityDenied
            );
            reserved(s.child_command(&root(), 1, "fresh", &create())?)?;
            Ok(())
        })
    }

    #[test]
    fn revocation_expiry_and_restore_generation_fence_accepted_templates() -> Result<()> {
        for cause in [
            "owner", "parent", "grant", "suspend", "recovery", "expired", "stale", "right",
            "review",
        ] {
            let mut db = enroll(Path::new(":memory:"))?;
            publish(&mut db, template())?;
            let first = db.write(TENANT, 101, |s| {
                reserved(s.child_command(&root(), 1, "child", &create())?)
            })?;
            db.write(TENANT, 102, |s| {
                match cause {
                    "owner" => s.a.change_ownership(SUPPORT, "user/ren")?,
                    "parent" => {
                        s.a.humans.remove("user/sam");
                    }
                    "grant" => s.a.revision_of_grants += 1,
                    "suspend" => s.a.suspended = true,
                    "recovery" => {
                        s.db.execute(
                            "UPDATE sites SET generation=generation+1 WHERE tenant=?1",
                            [TENANT],
                        )?;
                    }
                    "expired" => s.a.expires = 103,
                    "stale" => s.a.minimum += 1,
                    "right" => {
                        s.a.rights
                            .get_mut(SUPPORT)
                            .unwrap()
                            .remove("child.allocate");
                    }
                    _ => {
                        s.a.reviewers.remove("user/lee");
                    }
                }
                Ok(())
            })?;
            db.write(TENANT, 103, |s| {
                assert!(
                    s.child_command(&root(), 1, "more", &create()).is_err(),
                    "{cause}"
                );
                assert!(
                    s.child_reservation_live(&caller("service", &first))
                        .is_err(),
                    "{cause}"
                );
                assert_eq!(s.balance(&first)?["heldMicros"], 20);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn superseding_template_and_retirement_never_reset_compute_or_shared_budget() -> Result<()> {
        for resource in ["compute", "money", "payer"] {
            let mut db = enroll(Path::new(":memory:"))?;
            let t = Template {
                compute_ms: if resource == "compute" { 150 } else { 500 },
                micros: if resource == "money" { 30 } else { 100 },
                ..template()
            };
            publish(&mut db, t.clone())?;
            db.write(TENANT, 101, |s| {
                if resource == "payer" {
                    s.db.execute(
                        "INSERT INTO balances VALUES(?1,'prior',?2,'o','item',70,0,0,0,1)",
                        params![s.a.tenant, s.a.payer],
                    )?;
                }
                let child = reserved(s.child_command(&root(), 1, "child", &create())?)?;
                s.child_command(&root(), 1, "stop", &Command::Retire(child))?;
                Ok(())
            })?;
            publish(&mut db, Template { revision: 2, ..t })?;
            db.write(TENANT, 102, |s| {
                assert_eq!(
                    s.child_command(&root(), 2, "again", &create())?,
                    Outcome::CapacityDenied,
                    "{resource}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn nested_siblings_share_all_ancestor_limits_across_replacement() -> Result<()> {
        for (ms, cost) in [(6, 1), (1, 6)] {
            let mut db = enroll(Path::new(":memory:"))?;
            publish(
                &mut db,
                Template {
                    max_live: 5,
                    max_depth: 3,
                    max_descendants: 8,
                    ..template()
                },
            )?;
            db.write(TENANT, 101, |s| {
                let parent = reserved(s.child_command(
                    &root(),
                    1,
                    "parent",
                    &Command::Create(Allocation {
                        compute_ms: 10,
                        micros: 10,
                        onward: true,
                        ..spec()
                    }),
                )?)?;
                let actor = caller("service", &parent);
                let child = Command::Create(Allocation {
                    compute_ms: ms,
                    micros: cost,
                    onward: true,
                    ..spec()
                });
                let first = reserved(s.child_command(&actor, 1, "first", &child)?)?;
                assert_eq!(
                    s.child_command(&actor, 1, "sibling", &child)?,
                    Outcome::CapacityDenied
                );
                let nested = Command::Create(Allocation {
                    compute_ms: ms,
                    micros: cost,
                    ..spec()
                });
                // The immediate parent could cover this, the grandparent cannot.
                assert_eq!(
                    s.child_command(&caller("service", &first), 1, "deep", &nested)?,
                    Outcome::CapacityDenied
                );
                s.child_command(&actor, 1, "retire", &Command::Retire(first))?;
                assert_eq!(
                    s.child_command(&actor, 1, "after-retire", &child)?,
                    Outcome::CapacityDenied
                );
                let replacement =
                    reserved(s.child_command(&root(), 1, "replace", &Command::Replace(parent))?)?;
                let actor = caller("service", &replacement);
                assert_eq!(
                    s.child_command(&actor, 1, "after-replace", &child)?,
                    Outcome::CapacityDenied
                );
                reserved(s.child_command(
                    &actor,
                    1,
                    "remaining",
                    &Command::Create(Allocation {
                        compute_ms: 4,
                        micros: 4,
                        ..spec()
                    }),
                )?)?;
                Ok(())
            })?;
        }
        Ok(())
    }
}
