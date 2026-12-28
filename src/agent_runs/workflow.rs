//! The client owns attempts and budgets. A single namespace lock serializes
//! the mock worker, gateway and storage checks, including across CLI processes.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Owner, Start, template::ROUTE};
use crate::kube::server::random_uid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Usage {
    pub cost_micros: u64,
    pub tokens: u64,
    pub requests: u64,
    pub outbound_bytes: u64,
}

// Bounds the one supported operation. Only the mock provider can guarantee
// these maxima. A provider without hard caps cannot accept this reservation.
const MAXIMUM: Usage = Usage { cost_micros: 100, tokens: 128, requests: 1, outbound_bytes: 1024 };
pub(super) const ACTUAL: Usage = Usage { cost_micros: 42, tokens: 64, requests: 1, outbound_bytes: 256 };

impl Usage {
    fn add(self, more: Self, cap: Self) -> Result<Self> {
        let bounded = |a: u64, b, limit| a.checked_add(b).filter(|v| *v <= limit).context("agent run budget exceeded");
        Ok(Self {
            cost_micros: bounded(self.cost_micros, more.cost_micros, cap.cost_micros)?,
            tokens: bounded(self.tokens, more.tokens, cap.tokens)?,
            requests: bounded(self.requests, more.requests, cap.requests)?,
            outbound_bytes: bounded(self.outbound_bytes, more.outbound_bytes, cap.outbound_bytes)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Queued,
    Running,
    WaitingForApproval,
    Review,
    Cancelling,
    Cancelled,
    Expired,
    Succeeded,
    Failed,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Run {
    pub live: Option<super::live::Live>,
    pub run_id: String,
    pub owner: Owner,
    pub attempt_id: String,
    pub attempt_started: i64,
    pub deadline: i64,
    pub prior_attempts: Vec<String>,
    pub phase: Phase,
    pub cleanup_pending: bool,
    pub operation_id: String,
    pub approved: Option<String>,
    pub grants: Value,
    pub workspace_retention: String,
    pub manifest: Option<Value>,
    pub budget: Usage,
    pub spent: Usage,
    pub reserved: Option<Usage>,
    pub artifact: Option<Value>,
    // Only local lifecycle events. Never copy a provider body, a projected
    // token, raw stdout or caller-controlled text into the log.
    pub events: Vec<String>,
}

pub(super) fn digest(value: &Value) -> String {
    hex::encode(Sha256::digest(value.to_string()))
}

impl Run {
    pub fn new(owner: Owner, args: &Start, now: i64) -> Result<Self> {
        ensure!((1..=3600).contains(&args.seconds), "runtime must be 1..3600 seconds");
        let budget = if matches!(args.profile, super::Profile::Mock) {
            let cap = Usage {
                cost_micros: args.cost_micros.unwrap_or(MAXIMUM.cost_micros),
                tokens: args.tokens.unwrap_or(MAXIMUM.tokens),
                requests: args.requests.unwrap_or(MAXIMUM.requests),
                outbound_bytes: args.outbound_bytes.unwrap_or(MAXIMUM.outbound_bytes),
            };
            Usage::default().add(MAXIMUM, cap)?;
            cap
        } else {
            ensure!(
                args.cost_micros.is_none() && args.tokens.is_none() && args.requests.is_none() && args.outbound_bytes.is_none(),
                "trusted-oci cannot enforce provider budgets"
            );
            Usage::default()
        };
        Ok(Self {
            live: None,
            owner,
            run_id: random_uid(),
            attempt_id: random_uid(),
            attempt_started: now,
            prior_attempts: vec![],
            deadline: now + args.seconds,
            phase: Phase::Queued,
            cleanup_pending: true,
            operation_id: random_uid(),
            approved: None,
            budget,
            spent: Usage::default(),
            reserved: None,
            grants: json!({"action":"mock.publish", "route":ROUTE, "artifact":"report.json"}),
            workspace_retention: "delete".into(),
            manifest: None,
            artifact: None,
            events: vec!["queued".into()],
        })
    }

    pub fn terminal(&self) -> bool {
        matches!(self.phase, Phase::Cancelled | Phase::Expired | Phase::Succeeded | Phase::Failed)
    }

    pub fn expire(&mut self, now: i64) {
        if !self.terminal() && self.phase != Phase::Cancelling && now >= self.deadline {
            self.phase = Phase::Expired;
            self.events.push("deadline reached, access revoked".into());
        }
    }

    pub fn intent(&self) -> Value {
        json!({"owner":self.owner, "run_id":self.run_id, "operation_id":self.operation_id,
            "action":self.grants["action"], "arguments":{"route":self.grants["route"], "artifact":self.grants["artifact"]}, "expires":self.deadline})
    }

    pub fn status(&self) -> Value {
        let mut status = json!({
            "run_id":self.run_id, "attempt_id":self.attempt_id, "prior_attempts":self.prior_attempts,
            "owner":self.owner, "runtime":"mock", "phase":self.phase, "deadline":self.deadline,
            "lease":(self.phase == Phase::Running).then(|| json!({"attempt_id":self.attempt_id,"expires":self.deadline})),
            "workspace_retention":self.workspace_retention, "cleanup_pending":self.cleanup_pending,
            "operation":self.intent(), "approval_digest":digest(&self.intent()), "approved":self.approved.is_some(),
            "budget":self.budget, "spent":self.spent, "reserved":self.reserved, "manifest":self.manifest,
        });
        if let Some(live) = &self.live {
            status["runtime"] = json!("trusted-oci");
            status["job"] = json!(live);
            status["operation"] = Value::Null;
            status["approval_digest"] = Value::Null;
            status["lease"] = Value::Null;
        }
        status
    }

    pub fn approve(&mut self, confirmation: &str, now: i64) -> Result<()> {
        ensure!(self.phase == Phase::WaitingForApproval && now < self.deadline, "no pending approval");
        ensure!(confirmation == digest(&self.intent()), "approval does not match the requested operation");
        self.approved = Some(confirmation.to_owned());
        self.phase = Phase::Running;
        self.events.push("operation approved".into());
        Ok(())
    }

    pub fn cancel(&mut self) {
        if !self.terminal() && self.phase != Phase::Cancelling {
            self.phase = Phase::Cancelling;
            self.events.push("access revoked, awaiting cleanup".into());
        }
    }

    pub fn retry(&mut self, now: i64) -> Result<()> {
        ensure!(matches!(self.phase, Phase::Running | Phase::WaitingForApproval) && now < self.deadline, "attempt cannot be retried");
        ensure!(self.prior_attempts.len() < 3, "attempt limit reached");
        // One atomic replacement. The old lease stops matching both storage
        // and gateway before the queued replacement can enter Running.
        self.prior_attempts.push(std::mem::replace(&mut self.attempt_id, random_uid()));
        self.attempt_started = now;
        self.phase = Phase::Queued;
        self.events.push("old attempt fenced, replacement queued".into());
        Ok(())
    }

    pub fn check_lease(&self, attempt: &str, now: i64) -> Result<()> {
        ensure!(self.phase == Phase::Running && self.attempt_id == attempt && now < self.deadline, "attempt lease revoked or expired");
        Ok(())
    }

    pub fn reserve(&mut self, attempt: &str, now: i64, hard_caps: bool) -> Result<()> {
        self.check_lease(attempt, now)?;
        ensure!(hard_caps, "provider cannot guarantee hard caps");
        ensure!(self.approved.as_deref() == Some(&digest(&self.intent())), "approval missing or no longer valid");
        ensure!(self.reserved.is_none(), "reconcile outstanding operation first");
        self.spent.add(MAXIMUM, self.budget)?;
        self.reserved = Some(MAXIMUM);
        self.events.push("reserved provider limits".into());
        Ok(())
    }

    pub fn reconcile(&mut self, receipt: Option<Usage>) -> Result<()> {
        let reservation = self.reserved.context("missing reservation")?;
        let Some(actual) = receipt else {
            if !self.terminal() && self.phase != Phase::Cancelling {
                self.phase = Phase::Review;
                self.events.push("unknown outcome, human review required".into());
            }
            return Ok(());
        };
        Usage::default().add(actual, reservation)?;
        self.spent = self.spent.add(actual, self.budget)?;
        self.reserved = None;
        self.events.push("reconciled provider receipt".into());
        Ok(())
    }

    pub fn record(&mut self, report: Value) {
        self.manifest = Some(json!({"name":"report.json","sha256":digest(&report),"bytes":report.to_string().len()}));
        self.artifact = Some(report);
    }

    pub fn export(&self) -> Result<Value> {
        let report = self.artifact.as_ref().context("no saved artifact")?;
        ensure!(self.manifest.as_ref().context("missing manifest")?["sha256"] == digest(report), "report digest mismatch");
        Ok(report.clone())
    }

    pub fn finish(&mut self, attempt: &str, now: i64) -> Result<()> {
        self.check_lease(attempt, now)?;
        ensure!(self.spent.requests == 1 && self.reserved.is_none(), "operation still outstanding");
        let report = json!({"run_id":self.run_id,"operation_id":self.operation_id,"result":"mock published"});
        self.record(report);
        self.phase = Phase::Succeeded;
        self.events.push("report saved, access revoked".into());
        Ok(())
    }
}
