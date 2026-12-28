//! Optional, local-only notification sender. It opens a separate journal,
//! never an actor database, and knows neither Pod identities nor evidence.
use crate::contract::digest;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const ROUTE: &str = include_str!("../../contract/17-notification-route.yaml");
const OPERATOR: &str = "operator";
const SUBJECTS: [&str; 3] = ["cluster-west", "actors-shop-8", "oversight-shop-8"];
const CHANNELS: [&str; 5] = ["email", "slack", "sms", "voice", "webhook"];
type Destinations = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Definition {
    version: String,
    route: Schedule,
    bindings: Vec<Binding>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Schedule {
    id: String,
    revision: i64,
    template: String,
    acknowledge: String,
    stages: Vec<Stage>,
    on_all_channels_failed: String,
    ack_deadline_seconds: i64,
    on_exhausted: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stage {
    id: String,
    after_seconds: i64,
}

impl Schedule {
    fn steps(&self) -> impl Iterator<Item = (&str, i64)> {
        self.stages
            .iter()
            .map(|s| (s.id.as_str(), s.after_seconds))
            .chain([(OPERATOR, self.ack_deadline_seconds)])
    }
    fn stage(&self, index: i64) -> Result<&str> {
        Ok(self
            .steps()
            .nth(index.try_into()?)
            .context("unknown stage")?
            .0)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    component: String,
    revision: i64,
    publisher: String,
    scope: String,
    r#match: Rule,
    route_ref: String,
    destinations: Destinations,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    kind: String,
    severity: String,
}

impl Definition {
    fn load() -> Result<Self> {
        let d: Self = serde_yaml::from_str(ROUTE)?;
        let r = &d.route;
        ensure!(
            d.version == "v1alpha1"
                && r.id == "critical-on-call"
                && r.revision > 0
                && r.template == "minimal-alert"
                && r.acknowledge == "authenticated-responder"
                && r.on_all_channels_failed == "advance"
                && r.on_exhausted == OPERATOR
                && r.stages.len() == 4
                && r.stages[0].after_seconds == 0,
            "unreviewed route"
        );
        let mut last = -1;
        let mut stages = BTreeSet::new();
        for (id, at) in r.steps() {
            ensure!(
                stages.insert(id) && valid_id(id) && at > last && at <= 86400,
                "invalid schedule"
            );
            last = at;
        }
        let mut publishers = BTreeSet::new();
        let mut components = BTreeSet::new();
        for b in &d.bindings {
            ensure!(
                SUBJECTS.contains(&b.publisher.as_str())
                    && publishers.insert(&b.publisher)
                    && components.insert(&b.component)
                    && b.revision == 1
                    && b.route_ref == r.id
                    && b.r#match.severity == "critical",
                "ambiguous source"
            );
            d.validate(b)?;
        }
        ensure!(publishers.len() == SUBJECTS.len(), "missing binding");
        Ok(d)
    }
    fn by_component(&self, c: &str) -> Result<&Binding> {
        self.bindings
            .iter()
            .find(|b| b.component == c)
            .context("unknown component")
    }
    fn by_source(&self, p: &str, kind: &str) -> Result<&Binding> {
        let mut eligible = self
            .bindings
            .iter()
            .filter(|b| b.publisher == p && b.r#match.kind == kind);
        let binding = eligible.next().context("unknown source")?;
        ensure!(eligible.next().is_none(), "ambiguous source");
        Ok(binding)
    }
    fn by_publisher(&self, p: &str) -> Result<&Binding> {
        self.bindings
            .iter()
            .find(|b| b.publisher == p)
            .context("unknown publisher")
    }

    // Synthetic address book only. A new binding can't introduce a contact
    // or a channel. The operator is independent of primary and backup.
    fn contact(&self, c: &str, target: &str) -> Result<&str> {
        if c == "runner-health" && target == "operations/runner-secondary" {
            return Ok("slack");
        }
        self.by_component(c)?
            .destinations
            .values()
            .flat_map(|d| d.iter())
            .find_map(|(ch, t)| (target == t).then_some(ch.as_str()))
            .context("unapproved contact")
    }
    fn validate(&self, b: &Binding) -> Result<()> {
        let original = self.by_component(&b.component)?;
        ensure!(
            b.destinations.len() == self.route.stages.len() + 1,
            "extra or missing stage"
        );
        for (stage, _) in self.route.steps() {
            let ds = b.destinations.get(stage).context("missing stage")?;
            ensure!(!ds.is_empty(), "uncovered stage");
            for (channel, target) in ds {
                ensure!(
                    CHANNELS.contains(&channel.as_str())
                        && self.contact(&b.component, target)? == channel,
                    "wrong channel or destination"
                );
                // Backup and independent escalation cannot point at the primary.
                let reserved = |k: &str| {
                    original
                        .destinations
                        .get(k)
                        .is_some_and(|m| m.values().any(|v| v == target))
                };
                ensure!(
                    (stage == OPERATOR) == reserved(OPERATOR)
                        && (stage == "backup") == reserved("backup"),
                    "fallback loop"
                );
            }
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

#[derive(Clone, Serialize, Deserialize)]
struct Active {
    binding: Binding,
    // Eligibility checks can remove a contact immediately without changing
    // the approved recipient set. Rebinding always changes this revision.
    #[serde(default)]
    routing_revision: Option<i64>,
    disabled: bool,
    muted_until: i64,
    warning: bool,
    #[serde(default)]
    bypass_primary: bool,
    excluded: BTreeSet<String>,
    sms_limit: i64,
    voice_limit: i64,
    total_limit: i64,
}
impl Active {
    fn initial(binding: &Binding) -> Self {
        Self {
            binding: binding.clone(),
            routing_revision: Some(binding.revision),
            disabled: false,
            muted_until: 0,
            warning: false,
            bypass_primary: false,
            excluded: BTreeSet::new(),
            sms_limit: 100,
            voice_limit: 100,
            total_limit: 1000,
        }
    }
    fn pin(&self, def: &Definition) -> Result<String> {
        let mut binding = self.binding.clone();
        binding.revision = self.routing_revision.unwrap_or(binding.revision);
        def.pin(&binding)
    }
    fn save(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO bindings VALUES(?,?,?)",
            params![
                self.binding.component,
                self.binding.revision,
                serde_json::to_string(self)?
            ],
        )?;
        Ok(())
    }
    fn load(db: &Connection, c: &str, rev: Option<i64>) -> Result<Self> {
        let json: String = db.query_row(
            "SELECT definition FROM bindings WHERE component=? AND (?2 IS NULL OR revision=?2)
            ORDER BY revision DESC LIMIT 1",
            params![c, rev],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&json)?)
    }
}

struct Sender {
    db: Connection,
    def: Definition,
}
impl Sender {
    fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, Definition::load()?)
    }
    fn open_with(path: &Path, def: Definition) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;",
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let new = app == 0;
        if new {
            ensure!(
                tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                    .get::<_, i64>(0))?
                    == 0,
                "requires a dedicated empty journal"
            );
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.execute_batch("PRAGMA application_id=0x4c4b5047;")?;
            tx.execute("INSERT INTO profile VALUES(1,?,0)", [digest(&def)?])?;
            for b in &def.bindings {
                Active::initial(b).save(&tx)?;
                record(
                    &tx,
                    b,
                    0,
                    "enabled",
                    json!({"by":"fixture-bootstrap","reason":"reviewed-local-preset"}),
                )?;
            }
        } else {
            ensure!(
                app == 0x4c4b5047
                    && tx.query_row("SELECT digest FROM profile WHERE id=1", [], |r| r
                        .get::<_, String>(0))?
                        == digest(&def)?,
                "wrong journal or unreviewed schedule change"
            );
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS reviewed_bindings(
            episode TEXT PRIMARY KEY REFERENCES episodes(ref), digest TEXT NOT NULL) STRICT;",
        )?;
        tx.commit()?;
        Ok(Self { db, def })
    }
    fn write<T>(
        &mut self,
        at: i64,
        f: impl FnOnce(&Connection, &Definition) -> Result<T>,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            (0..=253402300799).contains(&at)
                && tx.execute("UPDATE profile SET clock=?1 WHERE clock<=?1", [at])? == 1,
            "notification clock regressed"
        );
        let result = f(&tx, &self.def)?;
        tx.commit()?;
        Ok(result)
    }
}

fn record(db: &Connection, b: &Binding, at: i64, outcome: &str, mut entry: Value) -> Result<()> {
    entry["component"] = json!(b.component);
    entry["publisher"] = json!(b.publisher);
    entry["scope"] = json!(b.scope);
    entry["kind"] = json!(b.r#match.kind);
    entry["rule"] = json!(b.route_ref);
    entry["bindingRevision"] = json!(b.revision);
    entry["at"] = json!(at);
    entry["outcome"] = json!(outcome);
    db.execute(
        "INSERT INTO audit(component,at,outcome,entry) VALUES(?,?,?,?)",
        params![b.component, at, outcome, serde_json::to_string(&entry)?],
    )?;
    Ok(())
}

mod admin;
mod delivery;
mod ingress;
mod trial;
pub use trial::trial;
mod service;
#[cfg(test)]
mod tests;
mod wire;
pub use service::serve;
pub use wire::{receiver, webhook};
mod review;
pub use review::{oversight_binding, reviewed_oversight};
