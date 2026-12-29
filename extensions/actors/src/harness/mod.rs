//! Independent model and workspace checks. Scripted workers use precisely
//! the same definitions for discovery and the model request. Native worker
//! images need their own external capture and host qualification.
mod cases;
pub mod connected;
pub mod goose;
mod measurement;
mod native;
pub mod pi;
pub mod provider;
pub mod rig;
pub mod worker;
pub mod workspace;

use crate::environment::{Binding, Observation, Plan, Profile, digest};
use anyhow::{Context, Result, ensure};
pub use cases::{ScriptedGateway, rehearse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use workspace::{CHANGE_LIMIT, Workspace, validate_path};

const SERVER: &str = "workspace";
const AUDIENCE: &str = "litek8s.dev/actors/workspace";
const PROTOCOL: &str = "2026-07-28";

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tool {
    pub server: String,
    pub audience: String,
    pub protocol: String,
    pub name: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bounds {
    pub paths: Option<Vec<String>>,
    pub recipes: Option<Vec<String>>,
}

impl Tool {
    fn load_skill(names: Vec<String>) -> Result<Self> {
        ensure!(
            (1..=8).contains(&names.len())
                && names.windows(2).all(|pair| pair[0] < pair[1])
                && names.iter().all(|n| (1..=48).contains(&n.len())
                    && n.starts_with(|c: char| c.is_ascii_lowercase())
                    && n.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
            "invalid_skill_names"
        );
        Ok(Self {
            server: SERVER.into(),
            audience: AUDIENCE.into(),
            protocol: PROTOCOL.into(),
            name: "load_skill".into(),
            input_schema: json!({"type":"object","additionalProperties":false,"required":["name"],
                "properties":{"name":{"type":"string","enum":names}}}),
        })
    }

    fn from_schema(name: &str, schema: &Value) -> Result<Self> {
        let properties = &schema["properties"];
        if name == "load_skill" {
            return Self::load_skill(serde_json::from_value(properties["name"]["enum"].clone())?);
        }
        Self::bounded(
            name,
            &Bounds {
                paths: serde_json::from_value(properties["path"]["enum"].clone())?,
                recipes: serde_json::from_value(properties["recipe"]["enum"].clone())?,
            },
        )
    }

    fn bounded(name: &str, limits: &Bounds) -> Result<Self> {
        let schema = match (name, &limits.paths, &limits.recipes) {
            ("read_file" | "propose_patch", Some(paths), None) => {
                ensure!(
                    !paths.is_empty() && paths.iter().collect::<BTreeSet<_>>().len() == paths.len(),
                    "invalid_paths"
                );
                for path in paths {
                    validate_path(path)?;
                }
                let mut schema = json!({"type":"object","additionalProperties":false,
                    "required":["path"],"properties":{"path":{"type":"string","enum":paths}}});
                if name == "propose_patch" {
                    schema["required"] = json!(["path", "before", "after"]);
                    schema["properties"]["before"] =
                        json!({"type":"string","minLength":1,"maxLength":CHANGE_LIMIT});
                    schema["properties"]["after"] =
                        json!({"type":"string","maxLength":CHANGE_LIMIT});
                }
                schema
            }
            ("request_test", None, Some(recipes)) if recipes == &["rust-test@3"] => {
                json!({"type":"object","additionalProperties":false,"required":["recipe"],
                    "properties":{"recipe":{"type":"string","enum":recipes}}})
            }
            _ => anyhow::bail!("unknown_tool_or_schema"),
        };
        Ok(Self {
            server: SERVER.into(),
            audience: AUDIENCE.into(),
            protocol: PROTOCOL.into(),
            name: name.into(),
            input_schema: schema,
        })
    }

    pub(crate) fn validate(&self, args: &Value) -> Result<()> {
        let fields = args.as_object().context("invalid_arguments")?;
        let required = self.input_schema["required"]
            .as_array()
            .context("missing_schema")?;
        ensure!(required.len() == fields.len(), "invalid_arguments");
        for key in required {
            let field = key.as_str().context("invalid_schema")?;
            let value = args[field].as_str().context("invalid_arguments")?;
            let schema = &self.input_schema["properties"][field];
            if let Some(values) = schema["enum"].as_array() {
                ensure!(values.contains(&args[field]), "argument_outside_scope");
            } else {
                ensure!(
                    value.len() <= CHANGE_LIMIT && (field != "before" || !value.is_empty()),
                    "invalid_arguments"
                );
            }
        }
        Ok(())
    }
}

/// The operator and actor each have to allow the exact adapter revision.
/// A draft pins a revision once. Changes to the default cannot edit it.
pub struct Registry {
    allowed: BTreeSet<String>,
    default: String,
    published: BTreeMap<String, String>,
}

impl Registry {
    pub fn new(default: &str, allowed: BTreeSet<String>) -> Result<Self> {
        ensure!(allowed.contains(default), "unknown_default");
        Ok(Self {
            default: default.into(),
            allowed,
            published: BTreeMap::new(),
        })
    }
    pub fn default_to(&mut self, id: &str) -> Result<()> {
        ensure!(self.allowed.contains(id), "unregistered_harness");
        self.default = id.to_owned();
        Ok(())
    }
    pub fn draft(&self, requested: Option<&str>, actor: &BTreeSet<String>) -> Result<String> {
        let id = requested.unwrap_or(&self.default);
        ensure!(
            self.allowed.contains(id) && actor.contains(id),
            "harness_unavailable"
        );
        Ok(id.into())
    }
    pub fn publish(
        &mut self,
        revision: &str,
        requested: Option<&str>,
        actor: &BTreeSet<String>,
    ) -> Result<()> {
        let selected = self.draft(requested, actor)?;
        ensure!(
            !revision.is_empty() && !self.published.contains_key(revision),
            "immutable_revision"
        );
        self.published.insert(revision.into(), selected);
        Ok(())
    }
    pub fn resolve(&self, revision: &str) -> Result<&str> {
        let id = self.published.get(revision).context("unknown_revision")?;
        ensure!(self.allowed.contains(id), "withdrawn_harness");
        Ok(id)
    }
    pub fn withdraw(&mut self, id: &str) {
        self.allowed.remove(id);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Catalog {
    pub scope: String,
    pub run: String,
    pub attempt: String,
    pub generation: u64,
    pub revision: u64,
    pub expires_at: i64,
    pub model: String,
    pub tools: Vec<Tool>,
}

impl Catalog {
    pub(crate) fn new(
        binding: &Binding,
        revision: u64,
        model: &str,
        limits: &BTreeMap<String, Bounds>,
    ) -> Result<Self> {
        let mut tools = vec![];
        for name in ["read_file", "propose_patch", "request_test"] {
            if let Some(bounds) = limits.get(name) {
                tools.push(Tool::bounded(name, bounds)?);
            }
        }
        ensure!(
            tools.len() == limits.len() && model == "code-review" && revision > 0,
            "unsupported_catalog"
        );
        Ok(Self {
            scope: digest(binding)?,
            run: binding.run.clone(),
            attempt: binding.attempt.clone(),
            generation: binding.generation,
            revision,
            expires_at: binding.expires_at,
            model: model.into(),
            tools,
        })
    }

    pub(crate) fn verify_schemas(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        for tool in &self.tools {
            ensure!(
                names.insert(&tool.name)
                    && *tool == Tool::from_schema(&tool.name, &tool.input_schema)?,
                "invalid_schema"
            );
        }
        Ok(())
    }

    fn verify(&self, plan: &Plan) -> Result<()> {
        self.verify_schemas()?;
        ensure!(
            self.scope == digest(&plan.binding)?
                && plan.profile == Profile::Review
                && plan.binding.run == self.run
                && plan.binding.attempt == self.attempt
                && plan.binding.generation == self.generation
                && plan.binding.expires_at == self.expires_at
                && plan.environment == format!("review@{}", self.revision)
                && plan.model.as_ref() == Some(&self.model)
                && self.tools.iter().map(|t| &t.name).eq(plan.mcp_tools.iter()),
            "plan_mismatch"
        );
        Ok(())
    }

    pub fn bind(&self, plan: &mut Plan) -> Result<()> {
        self.verify(plan)?;
        plan.catalog_digest = Some(digest(self)?);
        Ok(())
    }
}

/// Untrusted discovery can only narrow operator pins. An allowed name with a
/// different server, audience, protocol, or schema never satisfies a pin.
fn resolve(expected: &[Tool], advertised: &[Tool]) -> Result<()> {
    for pin in expected {
        let mut matches = advertised.iter().filter(|tool| tool.name == pin.name);
        ensure!(
            matches.next() == Some(pin) && matches.next().is_none(),
            "missing_or_ambiguous_tool"
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Report {
    pub run: String,
    pub attempt: String,
    pub generation: u64,
    pub sequence: u64,
    pub terminal: bool,
    pub reference: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Active,
    Revoked,
    Cancelling,
    Cancelled,
    Finished,
    Quarantined,
}

pub struct Gateway {
    pin: Catalog,
    binding: Binding,
    base: String,
    grant_revision: u64,
    evidence_until: i64,
    status: Status,
    reports: Vec<Report>,
    model_calls: u64,
    streaming: bool,
}

impl Gateway {
    pub fn start(
        plan: &Plan,
        observed: &Observation,
        pin: Catalog,
        adapter: &[Tool],
        discovery: &[Tool],
        now: i64,
    ) -> Result<Self> {
        ensure!(
            plan.differences(observed, now)?.is_empty(),
            "host_unverified"
        );
        ensure!(
            plan.catalog_digest == Some(digest(&pin)?),
            "unreviewed_catalog"
        );
        pin.verify(plan)?;
        let driver = worker::Driver::resolve(plan.harness.as_deref().context("missing_adapter")?)?;
        ensure!(
            plan.inventory.iter().any(|item| item == driver.inventory()),
            "worker_image_mismatch"
        );
        resolve(&pin.tools, adapter)?;
        resolve(&pin.tools, discovery)?;
        Ok(Self {
            pin,
            binding: plan.binding.clone(),
            base: plan
                .inputs
                .get("snapshot")
                .context("missing_snapshot")?
                .clone(),
            grant_revision: plan.binding.grant_revision,
            evidence_until: observed.valid_until.min(observed.observed_at + 30),
            status: Status::Active,
            reports: vec![],
            model_calls: 0,
            streaming: false,
        })
    }

    fn check(&self, catalog: &Catalog, revision: u64, now: i64) -> Result<()> {
        ensure!(
            self.status == Status::Active
                && self.grant_revision == revision
                && now < self.pin.expires_at
                && now < self.evidence_until
                && &self.pin == catalog,
            "stale_or_unapproved_request"
        );
        Ok(())
    }

    pub fn discover(&self, live: &[Tool], revision: u64, now: i64) -> Result<&Catalog> {
        self.check(&self.pin, revision, now)?;
        resolve(&self.pin.tools, live)?;
        Ok(&self.pin)
    }

    pub fn model(&mut self, actual: &Catalog, revision: u64, now: i64, stream: bool) -> Result<()> {
        self.check(actual, revision, now)?;
        ensure!(!self.streaming && self.model_calls < 32, "model_limit");
        self.model_calls += 1;
        self.streaming = stream;
        Ok(())
    }

    /// Model and worker checks are redundant. Every attempted tool call is
    /// validated here at the service boundary, even without a model call.
    pub fn execute(
        &self,
        workspace: &mut Workspace,
        actual: &Catalog,
        tool: &Tool,
        args: &Value,
        revision: u64,
        now: i64,
    ) -> Result<String> {
        self.check(actual, revision, now)?;
        ensure!(
            workspace.scope == self.pin.scope && workspace.base() == self.base,
            "snapshot_changed"
        );
        ensure!(self.pin.tools.contains(tool), "tool_not_approved");
        tool.validate(args)?;
        match tool.name.as_str() {
            "read_file" => Ok(workspace
                .read(args["path"].as_str().context("invalid_path")?)?
                .into()),
            "propose_patch" => workspace.propose(serde_json::from_value(args.clone())?),
            "request_test" => workspace.request(args["recipe"].as_str().context("invalid_recipe")?),
            _ => anyhow::bail!("tool_not_approved"),
        }
    }

    pub fn report(&mut self, event: Report, revision: u64, now: i64) -> Result<bool> {
        ensure!(
            event.run == self.pin.run
                && event.attempt == self.pin.attempt
                && event.generation == self.pin.generation,
            "wrong_attempt"
        );
        ensure!(
            (1..=256).contains(&event.sequence) && event.reference.len() <= 128,
            "invalid_report"
        );
        if let Some(old) = self.reports.get(event.sequence as usize - 1) {
            if old == &event {
                return Ok(false);
            }
            self.fence(Status::Quarantined);
            anyhow::bail!("conflicting_report")
        }
        self.check(&self.pin, revision, now)?;
        ensure!(
            event.sequence == self.reports.len() as u64 + 1,
            "report_gap"
        );
        if event.terminal {
            self.fence(Status::Finished);
        }
        self.reports.push(event);
        Ok(true)
    }

    pub fn status(&self) -> Status {
        self.status
    }
    pub fn model_calls(&self) -> u64 {
        self.model_calls
    }
    pub fn streaming(&self) -> bool {
        self.streaming
    }
    fn fence(&mut self, status: Status) {
        self.status = status;
        self.streaming = false;
    }
    pub fn revoke(&mut self) {
        if self.status == Status::Active {
            self.fence(Status::Revoked);
        }
    }
    pub fn cancel(&mut self) {
        if matches!(self.status, Status::Active | Status::Revoked) {
            self.fence(Status::Cancelling);
        }
    }
    pub fn confirm_stopped(&mut self, binding: &Binding) -> Result<()> {
        ensure!(
            self.status == Status::Cancelling && &self.binding == binding,
            "unconfirmed_cleanup"
        );
        self.fence(Status::Cancelled);
        Ok(())
    }
}
