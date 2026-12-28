//! D4. A synthetic repository is an independent source of truth for
//! reconciliation. Branch creation and opening a PR are separate effects.
use super::build::{Approval, Report};
use super::*;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    CreateBranch,
    OpenPullRequest,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Intent {
    action: Action,
    operation: String,
    tenant: String,
    repository: String,
    base_branch: String,
    base: String,
    branch: String,
    head: String,
    branch_receipt: Option<String>,
    diff: Patch,
    test: Report,
    grant_revision: u64,
    ci_effects: Vec<String>,
    maximum_micros: u64,
    payer: String,
}

#[derive(Clone, Serialize)]
struct Receipt {
    operation: String,
    intent: String,
    head: String,
    reference: String,
    charge: Amount,
}

/// Scripted provider with no generic Git, merge or deployment operation.
struct Repository {
    base: String,
    head: Option<String>,
    pull_requests: u64,
    ci_effects: Vec<String>,
    receipts: BTreeMap<String, Receipt>,
}

impl Repository {
    fn new(trial: &Development) -> Self {
        Self {
            base: trial.base.clone(),
            head: None,
            pull_requests: 0,
            ci_effects: vec![],
            receipts: BTreeMap::new(),
        }
    }

    fn validate(&self, intent: &Intent) -> Result<()> {
        ensure!(
            intent.repository == REPO
                && self.base == intent.base
                && intent.base_branch == "main"
                && intent.branch == "agent/stock"
                && intent.diff.path == SOURCE,
            "repository_changed"
        );
        ensure!(
            intent.ci_effects.is_empty() && self.ci_effects == intent.ci_effects,
            "unapproved_ci_effect"
        );
        match intent.action {
            Action::CreateBranch => ensure!(
                self.head.is_none() && intent.branch_receipt.is_none(),
                "branch_already_exists"
            ),
            Action::OpenPullRequest => {
                let receipt = self.receipts.get("branch-1").context("missing_branch")?;
                ensure!(
                    self.head.as_ref() == Some(&intent.head)
                        && intent.head == receipt.head
                        && intent.branch_receipt.as_ref() == Some(&digest(receipt)?)
                        && self.pull_requests == 0,
                    "head_mismatch"
                );
            }
        }
        Ok(())
    }

    fn apply(&mut self, intent: &Intent) -> Result<()> {
        let id = &intent.operation;
        let reviewed = digest(intent)?;
        if let Some(existing) = self.receipts.get(id) {
            ensure!(existing.intent == reviewed, "conflicting_write");
            return Ok(());
        }
        self.validate(intent)?;
        let reference = match intent.action {
            Action::CreateBranch => {
                self.head = Some(intent.head.clone());
                intent.branch.clone()
            }
            Action::OpenPullRequest => {
                self.pull_requests += 1;
                format!("synthetic-pr-{}", self.pull_requests)
            }
        };
        let charge = Amount::call(2, 0, serde_json::to_vec(intent)?.len() as u64);
        self.receipts.insert(
            id.clone(),
            Receipt {
                operation: id.clone(),
                intent: reviewed,
                head: intent.head.clone(),
                reference,
                charge,
            },
        );
        Ok(())
    }
}

impl Development {
    fn intent(&self, action: Action, report: &Report) -> Result<Intent> {
        report.verify(self)?;
        let diff = self.workspace.patches()[0].clone();
        let head = digest(&(REPO, &self.base, &diff))?;
        let (operation, branch_receipt) = match action {
            Action::CreateBranch => ("branch-1", None),
            Action::OpenPullRequest => (
                "pr-1",
                Some(
                    self.ledger
                        .receipt("branch-1")
                        .context("unconfirmed_branch")?
                        .to_owned(),
                ),
            ),
        };
        Ok(Intent {
            action,
            operation: operation.into(),
            tenant: self.plan.binding.tenant.clone(),
            repository: REPO.into(),
            base_branch: "main".into(),
            base: self.base.clone(),
            branch: "agent/stock".into(),
            head,
            branch_receipt,
            diff,
            test: report.clone(),
            grant_revision: self.parent_revision,
            ci_effects: vec![],
            maximum_micros: 5,
            payer: self.plan.binding.budget.clone(),
        })
    }

    fn issue(&mut self, provider: &Repository, intent: &Intent, approval: Approval) -> Result<()> {
        approval.verify(self, intent)?;
        ensure!(
            digest(intent)? == digest(&self.intent(intent.action, &intent.test)?)?,
            "changed_intent"
        );
        provider.validate(intent)?;
        let amount = Amount::call(
            intent.maximum_micros,
            0,
            serde_json::to_vec(intent)?.len() as u64,
        );
        self.ledger.reserve(&intent.operation, amount)?;
        self.timeline.push(json!({"stage":"D4","action":intent.action,"operation":intent.operation,"status":"issued",
            "review":approval,"repository":REPO,"base":intent.base,"head":intent.head,"branch":intent.branch,
            "ciEffects":intent.ci_effects,"maximum":amount}));
        Ok(())
    }

    fn reconcile(&mut self, provider: &Repository, intent: &Intent) -> Result<bool> {
        let Some(receipt) = provider.receipts.get(&intent.operation) else {
            ensure!(self.ledger.reserved(&intent.operation), "unknown_operation");
            return Ok(false);
        };
        ensure!(
            receipt.operation == intent.operation
                && receipt.intent == digest(intent)?
                && receipt.head == intent.head,
            "mismatched_receipt"
        );
        let proof = digest(receipt)?;
        if self.ledger.settle(
            &intent.operation,
            Evidence {
                receipt: proof.clone(),
                usage: receipt.charge,
                native_tokens: None,
            },
        )? {
            self.timeline.push(
                json!({"stage":"D4","operation":intent.operation,"status":"settled",
                "receipt":proof,"charge":receipt.charge,"reference":receipt.reference}),
            );
        }
        Ok(true)
    }

    pub(super) fn publish(&mut self, report: &Report) -> Result<u64> {
        let mut provider = Repository::new(self);
        for action in [Action::CreateBranch, Action::OpenPullRequest] {
            let intent = self.intent(action, report)?;
            let approval = Approval::scripted(self, &intent)?;
            self.issue(&provider, &intent, approval)?;
            provider.apply(&intent)?;
            // Simulate losing the response to each write independently.
            self.timeline
                .push(json!({"stage":"D4","operation":intent.operation,"status":"unknown"}));
            ensure!(self.reconcile(&provider, &intent)?, "unknown_outcome");
        }
        Ok(provider.pull_requests)
    }
}

#[cfg(test)]
mod tests {
    use super::super::build::edited;
    use super::*;
    #[test]
    fn independent_approvals_and_receipts_recover_two_lost_replies() -> Result<()> {
        let result = rehearse()?;
        assert_eq!(result["pullRequests"], 1);
        assert_eq!(result["usage"]["spent"]["micros"], 28);
        assert_eq!(result["usage"]["held"], json!({}));
        assert_eq!(
            result["timeline"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["status"] == "unknown")
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn never_reissue_on_absence_or_substitute_another_branch() -> Result<()> {
        let mut trial = edited()?;
        let report = trial.scripted_build()?;
        let mut provider = Repository::new(&trial);
        let branch = trial.intent(Action::CreateBranch, &report)?;
        let approval = Approval::scripted(&trial, &branch)?;
        provider.ci_effects.push("deploy".into());
        assert!(trial.issue(&provider, &branch, approval.clone()).is_err());
        provider.ci_effects.clear();
        let mut changed = branch.clone();
        changed.diff.after = "4".into();
        assert!(trial.issue(&provider, &changed, approval.clone()).is_err());
        trial.issue(&provider, &branch, approval.clone())?;
        assert!(!trial.reconcile(&provider, &branch)?);
        assert!(trial.ledger.reserved("branch-1"));
        assert!(trial.issue(&provider, &branch, approval.clone()).is_err());
        provider.apply(&branch)?;
        assert!(trial.intent(Action::OpenPullRequest, &report).is_err());
        trial.reconcile(&provider, &branch)?;
        let pr = trial.intent(Action::OpenPullRequest, &report)?;
        assert!(trial.issue(&provider, &pr, approval).is_err());
        let review = Approval::scripted(&trial, &pr)?;
        provider.head = Some("unapproved".into());
        assert!(trial.issue(&provider, &pr, review.clone()).is_err());
        provider.head = Some(branch.head.clone());
        trial.parent_revision += 1;
        assert!(trial.issue(&provider, &pr, review).is_err());
        assert_eq!(provider.pull_requests, 0);
        Ok(())
    }

    #[test]
    fn revoking_after_issue_allows_only_reconciliation() -> Result<()> {
        let mut trial = edited()?;
        let report = trial.scripted_build()?;
        let mut provider = Repository::new(&trial);
        let intent = trial.intent(Action::CreateBranch, &report)?;
        trial.issue(&provider, &intent, Approval::scripted(&trial, &intent)?)?;
        provider.apply(&intent)?;
        trial.parent_revision += 1;
        trial.reconcile(&provider, &intent)?;
        trial.reconcile(&provider, &intent)?;
        assert_eq!(trial.ledger.spent().micros, 26);
        assert!(trial.intent(Action::OpenPullRequest, &report).is_err());
        Ok(())
    }
}
