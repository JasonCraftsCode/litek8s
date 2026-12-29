//! Governed development pilot against scripted providers. No user checkout,
//! network, VM or repository credentials are opened by this rehearsal.
mod build;
pub mod document;
pub mod model;
mod publish;
pub mod repository;
pub mod usage;
use crate::{
    environment::{Observation, Plan, Profile, Selection, demo_binding, digest},
    harness::{
        Bounds, Catalog, Gateway,
        workspace::{Patch, Workspace},
    },
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use usage::{Amount, Evidence, Ledger, Tokens};

const REPO: &str = "example/stock";
const DOC: &str = "https://doc.rust-lang.org/std/macro.assert_eq.html";
const MODEL: &str = "scripted/code-review@1";
const SOURCE: &str = "src/lib.rs";
const TEST: &str = "tests/stock.rs";

/// Closed, independently approved documentation request. The clean fetcher
/// has no access to the project. The response is inert fixture content.
fn fetch_document(url: &str, private_context: bool) -> Result<&'static str> {
    ensure!(!private_context && url == DOC, "destination_denied");
    Ok("assert_eq! compares the two expressions.")
}

struct Development {
    now: i64,
    plan: Plan,
    workspace: Workspace,
    catalog: Catalog,
    gateway: Gateway,
    ledger: Ledger,
    timeline: Vec<Value>,
    base: String,
    parent_revision: u64,
}

impl Development {
    fn new() -> Result<Self> {
        let binding = demo_binding();
        let now = binding.expires_at - 300;
        let parent_revision = binding.grant_revision;
        let workspace = Workspace::new(
            &binding,
            BTreeMap::from([
                (SOURCE.into(), "pub const STOCK: u8 = 2;".into()),
                (TEST.into(), "assert_eq!(STOCK, 3);".into()),
            ]),
        )?;
        let base = digest(&(REPO, workspace.base()))?;
        let bounds: BTreeMap<String, Bounds> = serde_json::from_value(json!({
            "read_file":{"paths":[SOURCE,TEST]},
            "propose_patch":{"paths":[SOURCE]},
            "request_test":{"recipes":["rust-test@3"]}
        }))?;
        let catalog = Catalog::new(&binding, 19, "code-review", &bounds)?;
        let mut plan = Plan::rehearsal(
            Selection {
                profile: Profile::Review,
                harness: None,
                tools: None,
            },
            binding,
        )?;
        for (key, value) in [
            ("snapshot", workspace.base().to_owned()),
            ("commit", base.clone()),
            ("model", digest(&(MODEL, "offline", "synthetic-price@1"))?),
        ] {
            plan.inputs.insert(key.to_owned(), value);
        }
        catalog.bind(&mut plan)?;
        let host = Observation::scripted(&plan, now)?;
        let gateway = Gateway::start(
            &plan,
            &host,
            catalog.clone(),
            &catalog.tools,
            &catalog.tools,
            now,
        )?;
        let ledger = Ledger::new(Amount {
            micros: plan.limits.maximum_micros,
            tokens: 1024,
            outbound_bytes: 65536,
            requests: 20,
        });
        let timeline = vec![
            json!({"stage":"D1","plan":plan.digest()?,"attempt":plan.binding.attempt,"grantRevision":parent_revision,
            "actor":plan.binding.actor,"owner":plan.binding.owner,"runtime":plan.required_runtime,"boot":host.boot_id,
            "repository":REPO,"base":base,"catalog":catalog,"payer":plan.binding.budget,"maximumMicros":plan.limits.maximum_micros}),
        ];
        Ok(Self {
            now,
            plan,
            workspace,
            catalog,
            gateway,
            ledger,
            timeline,
            base,
            parent_revision,
        })
    }

    fn live(&self) -> Result<()> {
        ensure!(
            self.parent_revision == self.plan.binding.grant_revision
                && self.now < self.plan.binding.expires_at,
            "authority_lost"
        );
        ensure!(
            self.plan.inputs.get("commit") == Some(&self.base),
            "stale_base"
        );
        Ok(())
    }

    fn turn(&mut self, stage: &str, operation: &str, tool: &str, args: Value) -> Result<String> {
        self.live()?;
        let actual = self
            .gateway
            .discover(&self.catalog.tools, self.parent_revision, self.now)?
            .clone();
        let definition = actual
            .tools
            .iter()
            .find(|t| t.name == tool)
            .context("unknown_tool")?;
        let model_id = format!("model-{operation}");
        let bytes = serde_json::to_vec(&actual)?.len() as u64;
        self.ledger
            .reserve(&model_id, Amount::call(5, 128, bytes))?;
        self.gateway
            .model(&actual, self.parent_revision, self.now, false)?;
        let tokens = Tokens {
            input: Some(40),
            output: Some(20),
            reasoning: Some(5),
            cache_read: Some(4),
            cache_write: Some(0),
            reasoning_in_output: true,
            cache_in_input: true,
        };
        let model_usage = Amount::call(3, tokens.total()?.context("unknown_usage")?, bytes);
        self.ledger.settle(
            &model_id,
            Evidence {
                receipt: format!("model-usage-{operation}"),
                usage: model_usage,
                native_tokens: Some(tokens),
            },
        )?;
        let tool_usage = Amount::call(1, 0, serde_json::to_vec(&args)?.len() as u64);
        self.ledger.reserve(operation, tool_usage)?;
        let output = self.gateway.execute(
            &mut self.workspace,
            &actual,
            definition,
            &args,
            self.parent_revision,
            self.now,
        )?;
        self.ledger.settle(
            operation,
            Evidence {
                receipt: format!("tool-usage-{operation}"),
                usage: tool_usage,
                native_tokens: None,
            },
        )?;
        self.timeline.push(json!({"stage":stage,"operation":operation,"attempt":actual.attempt,"tool":tool,
            "model":MODEL,"modelUsage":model_usage,"toolUsage":tool_usage,"resultDigest":digest(&output)?}));
        Ok(output)
    }

    fn review(&mut self) -> Result<()> {
        let material = fetch_document(DOC, false)?;
        self.timeline
            .push(json!({"stage":"D1","cleanFetch":DOC,"resultDigest":digest(&material)?}));
        self.turn("D1", "read-source", "read_file", json!({"path":SOURCE}))?;
        self.turn("D1", "read-test", "read_file", json!({"path":TEST}))?;
        Ok(())
    }

    fn edit(&mut self, patch: Patch) -> Result<()> {
        self.turn("D2", "edit", "propose_patch", serde_json::to_value(&patch)?)?;
        let request = self.turn(
            "D2",
            "request",
            "request_test",
            json!({"recipe":"rust-test@3"}),
        )?;
        self.gateway.cancel();
        self.gateway.confirm_stopped(&self.plan.binding)?;
        self.timeline
            .push(json!({"stage":"D2","request":request,"status":"pending","cleanup":"confirmed"}));
        Ok(())
    }

    fn proposal() -> Patch {
        Patch {
            path: SOURCE.into(),
            before: "2".into(),
            after: "3".into(),
        }
    }
}

pub fn rehearse() -> Result<Value> {
    let mut trial = Development::new()?;
    trial.review()?;
    trial.edit(Development::proposal())?;
    let report = trial.scripted_build()?;
    let pull_requests = trial.publish(&report)?;
    Ok(
        json!({"profile":"scripted","pullRequests":pull_requests,"timeline":trial.timeline,"usage":trial.ledger,"liveExecution":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_sources_never_enter_fetcher_or_expand_tool_scope() -> Result<()> {
        assert!(fetch_document(DOC, true).is_err());
        assert!(fetch_document(&format!("{DOC}?source=private"), false).is_err());
        let mut trial = Development::new()?;
        trial.review()?;
        assert!(
            trial
                .turn("D1", "other", "read_file", json!({"path":"Cargo.toml"}))
                .is_err()
        );
        assert!(trial.turn("D1", "push", "push", json!({})).is_err());
        assert!(
            trial
                .edit(Patch {
                    path: TEST.into(),
                    ..Development::proposal()
                })
                .is_err()
        );
        assert!(trial.workspace.patches().is_empty());
        assert_eq!(trial.workspace.inbox_len(), 0);
        Ok(())
    }

    #[test]
    fn parent_loss_changed_base_and_sibling_spend_fence_edit() -> Result<()> {
        for cause in ["revoke", "change", "spend"] {
            let mut trial = Development::new()?;
            trial.review()?;
            match cause {
                "revoke" => trial.parent_revision += 1,
                "change" => trial.base.push('x'),
                _ => trial.ledger.reserve("sibling", Amount::call(92, 0, 0))?,
            }
            assert!(trial.edit(Development::proposal()).is_err());
            assert!(trial.workspace.patches().is_empty());
        }
        Ok(())
    }

    #[test]
    fn edit_creates_a_pending_request_and_stops_worker() -> Result<()> {
        let mut trial = Development::new()?;
        trial.review()?;
        trial.edit(Development::proposal())?;
        assert_eq!(trial.workspace.inbox_len(), 1);
        assert_eq!(trial.workspace.patches().len(), 1);
        assert_eq!(trial.gateway.status(), crate::harness::Status::Cancelled);
        assert_eq!(trial.ledger.spent().micros, 16);
        Ok(())
    }
}
