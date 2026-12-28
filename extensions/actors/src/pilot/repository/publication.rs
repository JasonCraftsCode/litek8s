//! Approval and receipt journal for the disposable remote. Commit an issue
//! record before contacting the forge. Recovery only performs signed lookups.
use super::{
    Candidate, Disposable, Review,
    evidence::ephemeral,
    forge::{Action, Forge, Receipt, Target},
};
use crate::{
    contract::digest,
    environment::offline::{Assignment, Signed},
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{SigningKey, VerifyingKey};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const APPROVAL_DOMAIN: &str = "litek8s.actors/disposable-human-review/v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Intent {
    pub target: Target,
    pub base_branch: String,
    pub operation: String,
    pub reviewer: String,
    pub expires_at: i64,
    pub report: String,
    pub downstream_ci: Vec<String>,
    pub projected_micros: u64,
}

/// This authority belongs to the disposable remote for its entire lifetime.
/// It is never serialized to the worker or the SQLite operation journal.
pub(super) struct Identities {
    reviewer: String,
    reviewer_key: VerifyingKey,
    supervisor: VerifyingKey,
    connector: SigningKey,
    forge: Forge,
}

/// The caller pins an independent reviewer and host key. Reconnecting must
/// preserve all three roles and can never rotate them from a request.
pub struct Publisher<'a> {
    repo: &'a Disposable,
    identities: &'a Identities,
    drop_write_replies: bool,
}

impl<'a> Publisher<'a> {
    pub fn new(
        repo: &'a Disposable,
        reviewer: String,
        reviewer_key: VerifyingKey,
        supervisor: VerifyingKey,
    ) -> Result<Self> {
        ensure!(
            !reviewer.is_empty()
                && reviewer_key != supervisor
                && !reviewer_key.is_weak()
                && !supervisor.is_weak(),
            "distinct_review_required"
        );
        let identities = if let Some(roles) = repo.publication.get() {
            roles
        } else {
            let connector = ephemeral()?;
            let forge = Forge::new(connector.verifying_key())?;
            repo.publication.get_or_init(|| Identities {
                reviewer: reviewer.clone(),
                reviewer_key,
                supervisor,
                connector,
                forge,
            })
        };
        ensure!(
            identities.reviewer == reviewer
                && identities.reviewer_key == reviewer_key
                && identities.supervisor == supervisor,
            "publication_identity_changed"
        );
        Ok(Self {
            repo,
            identities,
            drop_write_replies: false,
        })
    }

    pub fn revoke(&self) -> Result<()> {
        self.repo.revoke()
    }

    pub fn preview(
        &self,
        review: &Review,
        candidate: &Candidate,
        build: &Assignment,
        report: &[u8],
        action: Action,
        now: i64,
    ) -> Result<Intent> {
        ensure!(
            self.identities.reviewer != review.binding.owner
                && self.identities.reviewer != review.binding.actor,
            "ineligible_reviewer"
        );
        let regenerated = self.repo.stage(review, now, candidate.patch.clone())?;
        let pin = digest(&candidate)?;
        ensure!(
            pin == digest(&regenerated)?
                && build.candidate == pin
                && build.recipient == review.binding.owner
                && build.attempt != review.binding.attempt
                && build.generation > review.binding.generation
                && build.expires_at <= review.binding.expires_at,
            "unreviewed_change"
        );
        let test = build.verify(report, &self.identities.supervisor, now)?;
        let mut target = Target {
            repository: candidate.repository.clone(),
            base: candidate.base.clone(),
            head: candidate.head.clone(),
            candidate: pin.clone(),
            branch: format!("refs/heads/agent/{pin}"),
            action: Action::CreateBranch,
            branch_receipt: None,
        };
        if action == Action::OpenPullRequest {
            let branch = self
                .settled(&target.operation()?)?
                .context("branch_unresolved")?;
            ensure!(
                branch.payload.target == target
                    && self.repo.git.tip(&target.branch)? == candidate.head,
                "wrong_branch_head"
            );
            target.branch_receipt = Some(digest(&branch)?);
            target.action = action;
        }
        Ok(Intent {
            operation: target.operation()?,
            target,
            base_branch: "refs/heads/main".into(),
            reviewer: self.identities.reviewer.clone(),
            expires_at: build.expires_at,
            report: digest(&test)?,
            downstream_ci: vec![],
            projected_micros: match action {
                Action::CreateBranch => 1,
                Action::OpenPullRequest => 2,
            },
        })
    }

    fn settled(&self, operation: &str) -> Result<Option<Signed<Receipt>>> {
        let row: Option<(Vec<u8>, Vec<u8>)> = self
            .repo
            .db()?
            .query_row(
                "SELECT expected,receipt FROM operations WHERE operation=? AND receipt IS NOT NULL",
                [operation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((expected, bytes)) = row else {
            return Ok(None);
        };
        let proof: Signed<Receipt> = serde_json::from_slice(&bytes)?;
        self.identities
            .forge
            .verify_receipt(&proof, &serde_json::from_slice(&expected)?)?;
        ensure!(proof.payload.operation == operation, "wrong_issue");
        Ok(Some(proof))
    }

    /// A durable issue spends the approval exactly once. The branch and PR
    /// have different operation IDs, signatures, costs and observable proofs.
    pub fn send(
        &self,
        review: &Review,
        candidate: &Candidate,
        build: &Assignment,
        report: &[u8],
        approval: &Signed<Intent>,
        now: i64,
    ) -> Result<Signed<Receipt>> {
        let action = approval.payload.target.action;
        let intent = self.preview(review, candidate, build, report, action, now)?;
        approval.verify(APPROVAL_DOMAIN, &self.identities.reviewer_key)?;
        ensure!(
            digest(&approval.payload)? == digest(&intent)?,
            "intent_changed"
        );
        let expected = Receipt {
            operation: intent.operation.clone(),
            target: intent.target,
            approval: digest(approval)?,
            pull_request: match action {
                Action::CreateBranch => None,
                Action::OpenPullRequest => Some(1),
            },
        };
        {
            let mut db = self.repo.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            self.repo.active(&tx)?;
            let held: i64 = tx.query_row(
                "SELECT coalesce(sum(reserved),0) FROM operations",
                [],
                |r| r.get(0),
            )?;
            let test = build.verify(report, &self.identities.supervisor, now)?;
            let total = u64::try_from(held)?
                .checked_add(intent.projected_micros)
                .and_then(|n| n.checked_add(test.payload.cost_micros))
                .context("cost_overflow")?;
            ensure!(total <= review.ceiling_micros, "shared_budget_exhausted");
            tx.execute(
                "INSERT INTO operations(operation,approval,expected,reserved) VALUES(?,?,?,?)",
                params![
                    &expected.operation,
                    &expected.approval,
                    serde_jcs::to_vec(&expected)?,
                    i64::try_from(intent.projected_micros)?
                ],
            )?;
            tx.commit()?;
        }
        self.dispatch(expected, false, self.drop_write_replies)
    }

    fn dispatch(
        &self,
        expected: Receipt,
        lookup: bool,
        lose_reply: bool,
    ) -> Result<Signed<Receipt>> {
        let proof = self.identities.forge.call(
            self.repo,
            &self.identities.connector,
            expected,
            lookup,
            lose_reply,
        )?;
        let bytes = serde_jcs::to_vec(&proof)?;
        ensure!(self.repo.db()?.execute(
            "UPDATE operations SET receipt=?1 WHERE operation=?2 AND (receipt IS NULL OR receipt=?1)",
            params![bytes,&proof.payload.operation])?==1,"conflicting_receipt");
        Ok(proof)
    }

    pub fn reconcile(&self, operation: &str) -> Result<Signed<Receipt>> {
        let bytes: Vec<u8> = self.repo.db()?.query_row(
            "SELECT expected FROM operations WHERE operation=?",
            [operation],
            |r| r.get(0),
        )?;
        let expected: Receipt = serde_json::from_slice(&bytes)?;
        ensure!(expected.operation == operation, "wrong_issue");
        self.dispatch(expected, true, false)
    }
}

pub(super) fn simulate_lost_responses(
    repo: &Disposable,
    review: &Review,
    candidate: &Candidate,
    build: &Assignment,
    report: &[u8],
    supervisor: VerifyingKey,
    clock: impl Fn() -> i64,
) -> Result<Value> {
    let reviewer = ephemeral()?;
    let connect = || {
        Publisher::new(
            repo,
            "user/fixture-reviewer".into(),
            reviewer.verifying_key(),
            supervisor,
        )
    };
    let mut events = Vec::new();
    for action in [Action::CreateBranch, Action::OpenPullRequest] {
        let mut publisher = connect()?;
        publisher.drop_write_replies = true;
        let intent = publisher.preview(review, candidate, build, report, action, clock())?;
        let approval = Signed::issue(intent, APPROVAL_DOMAIN, &reviewer)?;
        let error = publisher
            .send(review, candidate, build, report, &approval, clock())
            .expect_err("disposable forge configured to drop the write response");
        ensure!(
            error.to_string() == "response_lost",
            "disposable_write_failed: {error}"
        );
        // Lose the entire client session before a fresh one performs lookup.
        let publisher = connect()?;
        let operation = &approval.payload.operation;
        ensure!(
            publisher.settled(operation)?.is_none(),
            "unexpected_settlement"
        );
        let proof = publisher.reconcile(operation)?;
        events.push(
            json!({"intent":approval.payload,"approval":proof.payload.approval,
            "response":"lost","freshLookupSession":true,"reconciled":proof}),
        );
    }
    let refs = repo.git.run(
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/actors/pull-requests/",
        ],
        &[],
        None,
    )?;
    ensure!(
        refs == "refs/actors/pull-requests/1\n",
        "pull_request_count"
    );
    Ok(
        json!({"provider":"local-test-forge","events":events,"pullRequests":1,
        "reviewer":"simulated","downstreamCi":[],"live":false}),
    )
}
