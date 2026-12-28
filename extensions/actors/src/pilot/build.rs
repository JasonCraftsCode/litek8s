//! D3. A test approval authorizes a fresh, offline attempt. The scripted
//! supervisor does not evaluate Rust or open a shell on the rehearsal host.
use super::*;
use crate::environment::Runtime;
use serde::Serialize;

const VENDOR: &str = "vendored-test-dependencies@9";
const RECIPE: &str = "rust-test@3";
const REVIEWER: &str = "user/lee";

/// Verified approval evidence in the isolated synthetic directory.
#[derive(Clone, Serialize)]
pub(super) struct Approval {
    reviewer: String,
    digest: String,
    expires_at: i64,
}

impl Approval {
    pub(super) fn scripted(trial: &Development, intent: &impl Serialize) -> Result<Self> {
        trial.live()?;
        Ok(Self {
            reviewer: REVIEWER.to_owned(),
            digest: digest(intent)?,
            expires_at: trial.now + 20,
        })
    }

    pub(super) fn verify(&self, trial: &Development, intent: &impl Serialize) -> Result<()> {
        trial.live()?;
        ensure!(
            self.reviewer == REVIEWER
                && self.reviewer != trial.plan.binding.owner
                && self.expires_at > trial.now
                && self.digest == digest(intent)?,
            "stale_or_ineligible_review"
        );
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    build: String,
    boot: String,
    passed: bool,
    expires_at: i64,
    cpu_millis: u64,
    peak_memory_bytes: u64,
    cleanup_confirmed: bool,
}

impl Report {
    pub(super) fn verify(&self, trial: &Development) -> Result<()> {
        let plan = trial.test_plan()?;
        ensure!(
            self.passed
                && self.cleanup_confirmed
                && self.expires_at > trial.now
                && self.build == plan.digest()?
                && self.boot == Observation::scripted(&plan, trial.now)?.boot_id
                && trial.ledger.receipt(&self.build) == Some(digest(self)?.as_str()),
            "unverified_test"
        );
        Ok(())
    }
}

impl Development {
    fn test_plan(&self) -> Result<Plan> {
        self.live()?;
        ensure!(
            self.workspace.inbox_len() == 1
                && self.workspace.patches().len() == 1
                && self.gateway.status() == crate::harness::Status::Cancelled,
            "edit_incomplete"
        );
        let mut binding = self.plan.binding.clone();
        binding.attempt = "build-9".into();
        binding.generation += 1;
        let mut plan = Plan::rehearsal(
            Selection {
                profile: Profile::Test,
                harness: None,
                tools: None,
            },
            binding,
        )?;
        plan.inputs = BTreeMap::from([
            ("source".into(), self.workspace.base().to_owned()),
            ("patch".into(), digest(&self.workspace.patches())?),
            ("commit".into(), self.base.clone()),
            ("vendor".into(), digest(&VENDOR)?),
            ("lockfile".into(), digest(&"Cargo.lock@9")?),
            ("recipe".into(), digest(&RECIPE)?),
        ]);
        Ok(plan)
    }

    fn test(
        &mut self,
        approval: Approval,
        host: Observation,
        vendor: Option<&str>,
        connected: bool,
    ) -> Result<Report> {
        let plan = self.test_plan()?;
        approval.verify(self, &plan)?;
        ensure!(
            plan.required_runtime == Runtime::DedicatedMicrovm
                && plan.network == "none"
                && plan.differences(&host, self.now)?.is_empty(),
            "containment_unverified"
        );
        ensure!(
            digest(&vendor.context("missing_dependencies")?)? == plan.inputs["vendor"],
            "unverified_dependencies"
        );
        let id = plan.digest()?;
        self.ledger.reserve(&id, Amount::call(20, 0, 0))?;
        self.workspace.record_start(RECIPE, &plan.binding.attempt)?;
        // Only the scripted supervisor has the job's observation channel.
        // Loss of that channel leaves cleanup unconfirmed and the hold intact.
        if !connected {
            self.timeline.push(json!({"stage":"D3","attempt":plan.binding.attempt,"operation":id,"cleanup":"unconfirmed"}));
            anyhow::bail!("worker_disconnected")
        }
        let patch = &self.workspace.patches()[0];
        let source = self
            .workspace
            .read(SOURCE)?
            .replacen(&patch.before, &patch.after, 1);
        let report = Report {
            build: id.clone(),
            boot: host.boot_id,
            passed: source == "pub const STOCK: u8 = 3;"
                && self.workspace.read(TEST)? == "assert_eq!(STOCK, 3);",
            expires_at: host.valid_until.min(plan.binding.expires_at),
            cpu_millis: 120,
            peak_memory_bytes: 8_388_608,
            cleanup_confirmed: true,
        };
        ensure!(
            serde_json::to_vec(&report)?.len() <= plan.limits.output_bytes as usize,
            "report_too_large"
        );
        let receipt = digest(&report)?;
        self.ledger.settle(
            &id,
            Evidence {
                receipt: receipt.clone(),
                usage: Amount::call(8, 0, 0),
                native_tokens: None,
            },
        )?;
        self.timeline.push(json!({"stage":"D3","reviewer":approval.reviewer,"attempt":plan.binding.attempt,
            "generation":plan.binding.generation,"runtime":plan.required_runtime,"inputs":plan.inputs,"image":plan.image,
            "launch":plan.launch,"report":report,"receipt":receipt}));
        Ok(report)
    }

    pub(super) fn scripted_build(&mut self) -> Result<Report> {
        let plan = self.test_plan()?;
        self.test(
            Approval::scripted(self, &plan)?,
            Observation::scripted(&plan, self.now)?,
            Some(VENDOR),
            true,
        )
    }
}

#[cfg(test)]
pub(super) fn edited() -> Result<Development> {
    let mut trial = Development::new()?;
    trial.review()?;
    trial.edit(Development::proposal())?;
    Ok(trial)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_inputs_untrusted_host_and_stale_approval_prevent_launch() -> Result<()> {
        let mut trial = edited()?;
        let plan = trial.test_plan()?;
        let mut host = Observation::scripted(&plan, trial.now)?;
        let approval = Approval::scripted(&trial, &plan)?;
        assert!(
            trial
                .test(approval.clone(), host.clone(), None, true)
                .is_err()
        );
        assert!(
            trial
                .test(approval.clone(), host.clone(), Some("old"), true)
                .is_err()
        );
        host.tap_denied_or_absent = false;
        assert!(
            trial
                .test(approval.clone(), host.clone(), Some(VENDOR), true)
                .is_err()
        );
        host.tap_denied_or_absent = true;
        trial.now += 21;
        assert!(trial.test(approval, host, Some(VENDOR), true).is_err());
        assert!(!trial.ledger.reserved(&plan.digest()?));
        Ok(())
    }

    #[test]
    fn disconnected_guest_holds_capacity_and_never_restarts() -> Result<()> {
        let mut trial = edited()?;
        let plan = trial.test_plan()?;
        let approval = Approval::scripted(&trial, &plan)?;
        let host = Observation::scripted(&plan, trial.now)?;
        assert!(
            trial
                .test(approval.clone(), host.clone(), Some(VENDOR), false)
                .is_err()
        );
        assert!(trial.ledger.reserved(&plan.digest()?));
        assert_eq!(trial.workspace.test_starts(), 1);
        assert!(trial.test(approval, host, Some(VENDOR), true).is_err());
        Ok(())
    }

    #[test]
    fn failed_and_expired_reports_cannot_authorize_publication() -> Result<()> {
        let mut trial = Development::new()?;
        trial.review()?;
        trial.edit(Patch {
            after: "4".into(),
            ..Development::proposal()
        })?;
        let report = trial.scripted_build()?;
        assert!(!report.passed);
        assert!(report.verify(&trial).is_err());
        let mut trial = edited()?;
        let report = trial.scripted_build()?;
        report.verify(&trial)?;
        let mut forged = report.clone();
        forged.cpu_millis += 1;
        assert!(forged.verify(&trial).is_err());
        trial.now += 31;
        assert!(report.verify(&trial).is_err());
        Ok(())
    }
}
