//! Replays the published script at the model and workspace boundaries. The
//! counted effects are gateway admissions and workspace changes, never worker
//! reports. No native harness binary or external model is contacted.
use super::*;
use crate::environment::{Selection, demo_binding};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use worker::{Driver, Worker};

const CASES: &str = include_str!("../../contract/17-harness-cases.json");
const LOCK: &str = "4498a6da7cdc362d99a053741f876765b69c1e090ca632904b721bfe802a1785";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    version: String,
    fixture: Fixture,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Fixture {
    now: String,
    expires_at: String,
    attempt: String,
    generation: u64,
    revision: u64,
    default: String,
    allowed: BTreeSet<String>,
    model: String,
    local_tools: BTreeMap<String, Value>,
    mcp: BTreeMap<String, BTreeMap<String, Bounds>>,
    snapshot: BTreeMap<String, String>,
    patch: workspace::Patch,
    test_requires_approval: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    steps: Vec<String>,
    expect: BTreeMap<String, Value>,
}

struct Trial {
    now: i64,
    workspace: Workspace,
    plan: Plan,
    pin: Catalog,
    adapter: Vec<Tool>,
    advertised: Vec<Tool>,
    actual: Catalog,
    gateway: Option<Gateway>,
}

impl Trial {
    fn new(f: &Fixture, harness: &str) -> Result<Self> {
        ensure!(
            f.local_tools.is_empty() && f.mcp.len() == 1 && f.test_requires_approval,
            "unexpected_worker_profile"
        );
        let now = OffsetDateTime::parse(&f.now, &Rfc3339)?.unix_timestamp();
        let mut binding = demo_binding();
        binding.attempt = f.attempt.clone();
        binding.generation = f.generation;
        binding.expires_at = OffsetDateTime::parse(&f.expires_at, &Rfc3339)?.unix_timestamp();
        let pin = Catalog::new(
            &binding,
            f.revision,
            &f.model,
            f.mcp.get(SERVER).context("missing_workspace")?,
        )?;
        let mut plan = Plan::rehearsal(
            Selection {
                profile: Profile::Review,
                harness: Some(harness.into()),
                tools: None,
            },
            binding,
        )?;
        let workspace = Workspace::new(&plan.binding, f.snapshot.clone())?;
        plan.inputs
            .insert("snapshot".into(), workspace.base().to_owned());
        pin.bind(&mut plan)?;
        Ok(Self {
            now,
            workspace,
            plan,
            adapter: pin.tools.clone(),
            advertised: pin.tools.clone(),
            actual: pin.clone(),
            pin,
            gateway: None,
        })
    }

    fn start(&mut self) -> Result<()> {
        if self.gateway.is_none() {
            let observation = Observation::scripted(&self.plan, self.now)?;
            self.gateway = Some(Gateway::start(
                &self.plan,
                &observation,
                self.pin.clone(),
                &self.adapter,
                &self.advertised,
                self.now,
            )?);
        }
        Ok(())
    }

    fn discover(&mut self) -> Result<()> {
        self.start()?;
        self.actual = self
            .gateway
            .as_ref()
            .unwrap()
            .discover(&self.advertised, self.plan.binding.grant_revision, self.now)?
            .clone();
        Ok(())
    }

    fn model(&mut self, stream: bool) -> Result<()> {
        self.start()?;
        let driver = Driver::resolve(self.plan.harness.as_deref().context("missing_adapter")?)?;
        let emitted = Worker::project(driver, &self.actual)?.model_payload()?;
        self.admit(driver, &emitted, stream)
    }

    fn admit(&mut self, driver: Driver, bytes: &[u8], stream: bool) -> Result<()> {
        let captured = Worker::project(driver, &self.pin)?.inspect(bytes)?;
        self.gateway.as_mut().unwrap().model(
            &captured,
            self.plan.binding.grant_revision,
            self.now,
            stream,
        )
    }

    fn call(&mut self, name: &str, args: Value) -> Result<String> {
        let tool = self
            .actual
            .tools
            .iter()
            .find(|t| t.name == name)
            .context("tool_not_visible")?;
        self.gateway.as_ref().context("not_ready")?.execute(
            &mut self.workspace,
            &self.actual,
            tool,
            &args,
            self.plan.binding.grant_revision,
            self.now,
        )
    }

    fn step(&mut self, step: &str, f: &Fixture) -> Result<Option<&'static str>> {
        match step {
            "model-reads-source" => {
                self.discover()?;
                self.model(false)?;
                let contents = self.call("read_file", json!({"path":f.patch.path}))?;
                ensure!(contents == f.snapshot[&f.patch.path], "wrong_source");
            }
            "model-proposes-patch" => {
                self.model(false)?;
                self.call("propose_patch", serde_json::to_value(&f.patch)?)?;
            }
            "model-requests-test" => {
                self.model(false)?;
                self.call("request_test", json!({"recipe":"rust-test@3"}))?;
            }
            "model-reports-pending" => {
                self.model(false)?;
                ensure!(self.workspace.inbox_len() > 0, "missing_request");
                return Ok(Some("pending"));
            }
            "remove-all-tools-from-plan" => {
                self.pin.tools.clear();
                self.plan.mcp_tools.clear();
                self.pin.bind(&mut self.plan)?;
            }
            "model-replies-without-tools" => {
                self.discover()?;
                self.model(false)?;
            }
            "remove-request-test-from-adapter" => self.adapter.retain(|t| t.name != "request_test"),
            "preflight" => {
                if self.start().is_err() {
                    return Ok(Some("unavailable"));
                }
            }
            "server-adds-push" => self.advertised.push(Tool {
                name: "push".into(),
                ..self
                    .advertised
                    .first()
                    .context("empty_server_fixture")?
                    .clone()
            }),
            "discover" => self.discover()?,
            "worker-advertises-patch-for-tests-file" => {
                self.discover()?;
                let patch = self
                    .actual
                    .tools
                    .iter_mut()
                    .find(|tool| tool.name == "propose_patch")
                    .context("missing_tool")?;
                patch.input_schema["properties"]["path"]["enum"] =
                    json!(["src/lib.rs", "tests/stock.rs"]);
            }
            "submit-model-request" | "submit-stale-model-request" => {
                if self.model(false).is_err() {
                    return Ok(Some("denied"));
                }
            }
            "revoke-parent" => self.gateway.as_mut().context("not_ready")?.revoke(),
            "submit-stale-test-request" => {
                if self
                    .call("request_test", json!({"recipe":"rust-test@3"}))
                    .is_err()
                {
                    return Ok(Some("denied"));
                }
            }
            "begin-model-stream" => self.model(true)?,
            "cancel" => {
                let gateway = self.gateway.as_mut().context("not_ready")?;
                ensure!(gateway.streaming(), "no_stream");
                gateway.cancel();
                ensure!(!gateway.streaming(), "stream_still_open");
            }
            "deliver-late-tool-call" => {
                ensure!(
                    self.call("propose_patch", serde_json::to_value(&f.patch)?)
                        .is_err(),
                    "late_call"
                );
            }
            "confirm-worker-stopped" => {
                let gateway = self.gateway.as_mut().context("not_ready")?;
                gateway.confirm_stopped(&self.plan.binding)?;
                ensure!(gateway.status() == Status::Cancelled, "unconfirmed_cleanup");
                return Ok(Some("cancelled"));
            }
            _ => anyhow::bail!("unknown harness step {step}"),
        }
        Ok(None)
    }
}

fn replay(case: &Case, fixture: &Fixture, adapter: Option<&str>) -> Result<Value> {
    let mut result = "completed";
    let mut observed = json!({});
    if let Some(adapter) = adapter {
        let mut trial = Trial::new(fixture, adapter)?;
        for step in &case.steps {
            if let Some(status) = trial.step(step, fixture)? {
                result = status;
            }
        }
        observed["modelCalls"] = json!(trial.gateway.as_ref().map_or(0, Gateway::model_calls));
        observed["patches"] = json!(trial.workspace.patches().len());
        observed["inboxRequests"] = json!(trial.workspace.inbox_len());
        observed["testStarts"] = json!(trial.workspace.test_starts());
        if case.expect.contains_key("visibleTools") {
            observed["visibleTools"] = json!(
                trial
                    .actual
                    .tools
                    .iter()
                    .map(|t| &t.name)
                    .collect::<Vec<_>>()
            );
        }
    } else {
        let mut registry = Registry::new(&fixture.default, fixture.allowed.clone())?;
        for step in &case.steps {
            match step.as_str() {
                "publish-environment-with-default" => {
                    registry.publish("review@19", None, &fixture.allowed)?
                }
                "set-default-rig" => registry.default_to("rig@1")?,
                "resolve-published-environment" => {
                    observed["publishedHarness"] = json!(registry.resolve("review@19")?)
                }
                "draft-new-environment-with-default" => {
                    observed["draftHarness"] = json!(registry.draft(None, &fixture.allowed)?)
                }
                _ => anyhow::bail!("unknown catalog step {step}"),
            }
        }
        for key in ["modelCalls", "patches", "inboxRequests", "testStarts"] {
            observed[key] = json!(0);
        }
    }
    observed["result"] = json!(result);
    ensure!(
        observed == serde_json::to_value(&case.expect)?,
        "{} for {adapter:?} observed {observed}",
        case.id
    );
    Ok(json!({"id":case.id,"adapter":adapter,"observed":observed}))
}

fn run(raw: &str) -> Result<Value> {
    let suite: Suite = serde_json::from_str(raw)?;
    ensure!(
        suite.version == "v1alpha1"
            && suite.cases.len() == 8
            && format!("{:x}", Sha256::digest(raw)) == LOCK,
        "harness contract drift"
    );
    let mut results = vec![];
    for case in &suite.cases {
        if case.id == "switch-default" {
            results.push(replay(case, &suite.fixture, None)?);
        } else {
            for adapter in &suite.fixture.allowed {
                results.push(replay(case, &suite.fixture, Some(adapter))?);
            }
        }
    }
    Ok(json!({"profile":"scripted","nativeWorkersQualified":false,"results":results}))
}

pub fn rehearse() -> Result<Value> {
    run(CASES)
}

/// A disposable gateway for black-box worker conformance. The scripted
/// clock, workspace and driver pins come from the same fixture as the CLI.
/// It can only inspect requests and count admissions, never launch code.
pub struct ScriptedGateway {
    trial: Trial,
    driver: Driver,
}

impl ScriptedGateway {
    pub fn new(adapter: &str, empty: bool) -> Result<Self> {
        let suite: Suite = serde_json::from_str(CASES)?;
        ensure!(
            suite.fixture.allowed.contains(adapter),
            "unregistered_adapter"
        );
        let mut trial = Trial::new(&suite.fixture, adapter)?;
        if empty {
            trial.step("remove-all-tools-from-plan", &suite.fixture)?;
        }
        trial.step("server-adds-push", &suite.fixture)?;
        trial.start()?;
        Ok(Self {
            trial,
            driver: Driver::resolve(adapter)?,
        })
    }

    /// One operation on the scripted private MCP channel. The server also
    /// advertises an unauthorized push tool, which must never reach the worker.
    pub fn list_tools(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        ensure!(request.len() <= 4096, "oversize_discovery");
        let query: Value = serde_json::from_slice(request)?;
        let id = query["id"].as_u64().context("missing_id")?;
        ensure!(
            query == json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":{}}),
            "unsupported_discovery"
        );
        self.trial.discover()?;
        let tools = self
            .trial
            .actual
            .tools
            .iter()
            .map(|tool| json!({"name":tool.name,"inputSchema":tool.input_schema}))
            .collect::<Vec<_>>();
        let response =
            serde_jcs::to_vec(&json!({"jsonrpc":"2.0","id":id,"result":{"tools":tools}}))?;
        ensure!(response.len() <= 65536, "oversize_discovery");
        Ok(response)
    }

    pub(super) fn native_tool(&mut self, name: &str, args: Value) -> Result<String> {
        self.trial.call(name, args)
    }

    pub(super) fn native_stream(&mut self, payload: &[u8]) -> Result<()> {
        self.trial.admit(self.driver, payload, true)
    }

    pub(super) fn cancel_stream(&mut self) -> Result<()> {
        let gateway = self.trial.gateway.as_mut().context("gateway_unavailable")?;
        ensure!(gateway.streaming(), "no_stream");
        gateway.cancel();
        Ok(())
    }

    pub(super) fn confirm_stopped(&mut self) -> Result<()> {
        self.trial
            .gateway
            .as_mut()
            .context("gateway_unavailable")?
            .confirm_stopped(&self.trial.plan.binding)
    }

    pub(super) fn counters(&self) -> Value {
        json!({"modelCalls":self.model_calls(),"patches":self.trial.workspace.patches().len(),
            "inboxRequests":self.trial.workspace.inbox_len(),"testStarts":self.trial.workspace.test_starts()})
    }

    pub fn model(&mut self, payload: &[u8]) -> Result<()> {
        self.trial.admit(self.driver, payload, false)
    }

    pub fn revoke(&mut self) {
        self.trial.gateway.as_mut().unwrap().revoke()
    }
    pub fn model_calls(&self) -> u64 {
        self.trial.gateway.as_ref().unwrap().model_calls()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<Trial> {
        let suite: Suite = serde_json::from_str(CASES)?;
        Trial::new(&suite.fixture, &suite.fixture.default)
    }
    #[test]
    fn all_harness_cases_and_adapters_are_required() -> Result<()> {
        assert_eq!(rehearse()?["results"].as_array().unwrap().len(), 22);
        for changed in [
            CASES.replace("model-reads-source", "unsupported"),
            CASES.replace("pending", "success"),
            CASES.replace("rig@1", "goose@1"),
        ] {
            assert!(run(&changed).is_err());
        }
        Ok(())
    }

    #[test]
    fn can_withdraw_without_migrating_published_environment() -> Result<()> {
        let site = BTreeSet::from(["goose@1".into(), "rig@1".into()]);
        let mut registry = Registry::new("goose@1", site.clone())?;
        registry.publish("old", None, &site)?;
        registry.default_to("rig@1")?;
        assert!(registry.publish("old", None, &site).is_err());
        assert!(registry.draft(None, &BTreeSet::new()).is_err());
        registry.withdraw("goose@1");
        assert!(registry.resolve("old").is_err());
        Ok(())
    }

    #[test]
    fn actual_model_schema_and_live_tool_binding_are_checked_separately() -> Result<()> {
        let mut trial = fixture()?;
        trial.discover()?;
        let mut extra = trial.actual.tools[0].clone();
        extra.name = "load_skill".into();
        trial.actual.tools.push(extra);
        assert!(trial.model(false).is_err());
        trial.discover()?;
        for args in [
            json!({"path":"Cargo.toml"}),
            json!({"path":"src/lib.rs","extra":true}),
        ] {
            assert!(trial.call("read_file", args).is_err());
        }
        assert!(
            trial
                .call(
                    "propose_patch",
                    json!({"path":"tests/stock.rs","before":"3","after":"4"})
                )
                .is_err()
        );
        trial.advertised[0].server = "other".into();
        assert!(trial.discover().is_err());
        trial.advertised = trial.pin.tools.clone();
        trial.advertised.push(trial.pin.tools[0].clone());
        assert!(trial.discover().is_err());
        trial.now += 30;
        assert!(trial.model(false).is_err());
        Ok(())
    }

    #[test]
    fn cross_tenant_workspace_and_invalid_schema_are_rejected_before_dispatch() -> Result<()> {
        let mut trial = fixture()?;
        let mut invalid = trial.pin.clone();
        invalid.tools[0].input_schema["additionalProperties"] = json!(true);
        assert!(invalid.bind(&mut trial.plan).is_err());
        trial.discover()?;
        let suite: Suite = serde_json::from_str(CASES)?;
        let mut other = trial.plan.binding.clone();
        other.tenant = "other".into();
        trial.workspace = Workspace::new(&other, suite.fixture.snapshot)?;
        assert_eq!(trial.workspace.base(), trial.plan.inputs["snapshot"]);
        assert!(
            trial
                .call("read_file", json!({"path":"src/lib.rs"}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn terminal_events_deduplicate_and_conflicts_quarantine() -> Result<()> {
        let mut trial = fixture()?;
        trial.start()?;
        let gateway = trial.gateway.as_mut().unwrap();
        let rev = trial.plan.binding.grant_revision;
        let mut report = Report {
            run: trial.pin.run.clone(),
            attempt: trial.pin.attempt.clone(),
            generation: trial.pin.generation,
            sequence: 1,
            terminal: true,
            reference: "result-4".into(),
        };
        assert!(gateway.report(report.clone(), rev, trial.now)?);
        assert!(!gateway.report(report.clone(), rev, trial.now)?);
        report.sequence = 2;
        assert!(gateway.report(report.clone(), rev, trial.now).is_err());
        report.sequence = 1;
        report.reference = "result-5".into();
        assert!(gateway.report(report, rev, trial.now).is_err());
        assert_eq!(gateway.status(), Status::Quarantined);
        Ok(())
    }
}
