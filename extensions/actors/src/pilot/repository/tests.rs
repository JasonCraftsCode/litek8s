use super::*;
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn installed_git() -> (PathBuf, String) {
    let path = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("git"))
        .find(|p| p.is_file())
        .expect("disposable repository tests require Git in PATH");
    let pin = hex::encode(Sha256::digest(fs::read(&path).unwrap()));
    (path, pin)
}

fn setup() -> Result<(Disposable, Review, Patch, i64)> {
    let (executable, pin) = installed_git();
    let (review, files, patch) = fixture();
    let now = review.binding.expires_at - 30;
    Ok((
        Disposable::create(&executable, &pin, files, &review)?,
        review,
        patch,
        now,
    ))
}

#[test]
fn pin_is_required_before_git_can_run() {
    let (path, pin) = installed_git();
    assert!(Git::new(&path, &"0".repeat(64)).is_err());
    assert!(Git::new(Path::new("git"), &pin).is_err());
}

#[test]
fn reads_and_stages_exactly_one_blob_without_moving_main() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let root = repo.git.root().to_owned();
    let snapshot = repo.snapshot(&review, now)?;
    assert_eq!(snapshot.read("src/lib.rs")?, "pub const STOCK: u8 = 2;\n");
    assert!(snapshot.read("private.txt").is_err());
    assert!(snapshot.read("../private.txt").is_err());
    for path in ["tests/stock.rs", "private.txt", "src/../src/lib.rs"] {
        assert!(
            repo.stage(
                &review,
                now,
                Patch {
                    path: path.into(),
                    ..patch.clone()
                }
            )
            .is_err()
        );
    }
    let candidate = repo.stage(&review, now, patch.clone())?;
    assert_eq!(
        repo.git.file(&candidate.head, "src/lib.rs")?,
        "pub const STOCK: u8 = 3;\n"
    );
    assert_eq!(repo.git.file(&candidate.head, "private.txt")?, "excluded\n");
    assert_eq!(repo.git.tip(MAIN)?, candidate.base);
    assert_eq!(
        repo.git.run(
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                &candidate.head
            ],
            &[],
            None
        )?,
        "src/lib.rs\n"
    );
    assert_eq!(repo.stage(&review, now, patch)?.head, candidate.head);
    drop(repo);
    assert!(!root.exists());
    Ok(())
}

#[test]
fn changed_base_or_approval_fences_snapshot_and_patch() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let mut changed = review.clone();
    changed.binding.grant_revision += 1;
    assert!(repo.snapshot(&changed, now).is_err());
    assert!(repo.stage(&changed, now, patch.clone()).is_err());
    assert!(repo.snapshot(&review, review.binding.expires_at).is_err());
    changed = review.clone();
    changed.readable.insert("private.txt".into());
    assert!(repo.snapshot(&changed, now).is_err());
    let change = repo.stage(&review, now, patch.clone())?;
    repo.git
        .run(&["update-ref", MAIN, &change.head, &change.base], &[], None)?;
    assert!(repo.stage(&review, now, patch).is_err());
    Ok(())
}

#[test]
fn drops_both_responses_and_opens_one_pull_request() -> Result<()> {
    let (path, pin) = installed_git();
    let report = trial(&path, &pin)?;
    assert_eq!(report["publication"]["pullRequests"], 1);
    assert_eq!(report["projectCodeExecuted"], false);
    let events = report["publication"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    for event in events {
        assert_eq!(event["response"], "lost");
        assert_eq!(event["freshLookupSession"], true);
        assert_eq!(
            event["intent"]["operation"],
            event["reconciled"]["payload"]["operation"]
        );
    }
    assert_ne!(
        events[0]["intent"]["operation"],
        events[1]["intent"]["operation"]
    );
    assert_ne!(events[0]["approval"], events[1]["approval"]);
    assert_eq!(
        events[1]["intent"]["target"]["branchReceipt"],
        digest(&events[0]["reconciled"])?
    );
    Ok(())
}

use super::publication::{APPROVAL_DOMAIN, Publisher};
use crate::environment::offline::Signed;

#[test]
fn review_is_fenced_before_issue_and_replay_cannot_replace_it() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let candidate = repo.stage(&review, now, patch)?;
    let (build, host, test) = evidence::simulated(&candidate, &review, now)?;
    let report = serde_json::to_vec(&test)?;
    let reviewer = evidence::ephemeral()?;
    let signer = reviewer.verifying_key();
    let publisher = Publisher::new(&repo, "user/other".into(), signer, host.verifying_key())?;
    let preview = |action| publisher.preview(&review, &candidate, &build, &report, action, now);
    assert!(preview(Action::OpenPullRequest).is_err());
    let intent = preview(Action::CreateBranch)?;
    let approval = Signed::issue(intent.clone(), APPROVAL_DOMAIN, &reviewer)?;
    let send = |approval: &Signed<publication::Intent>| {
        publisher.send(&review, &candidate, &build, &report, approval, now)
    };
    let mut changed = intent.clone();
    changed.downstream_ci.push("deploy".into());
    assert!(send(&Signed::issue(changed, APPROVAL_DOMAIN, &reviewer)?).is_err());
    assert!(send(&Signed::issue(intent.clone(), APPROVAL_DOMAIN, &host)?).is_err());
    let mut edited = candidate.clone();
    edited.patch.after = "= 4;".into();
    assert!(
        publisher
            .send(&review, &edited, &build, &report, &approval, now)
            .is_err()
    );
    assert!(
        publisher
            .send(
                &review,
                &candidate,
                &build,
                &report,
                &approval,
                build.expires_at
            )
            .is_err()
    );
    assert!(repo.git.tip(&intent.target.branch).is_err());
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(|| send(&approval));
        let two = scope.spawn(|| send(&approval));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(repo.git.tip(&intent.target.branch)?, candidate.head);
    assert!(send(&approval).is_err());
    let pr = preview(Action::OpenPullRequest)?;
    let open = Signed::issue(pr, APPROVAL_DOMAIN, &reviewer)?;
    publisher.revoke()?;
    assert!(send(&open).is_err());
    assert!(repo.git.tip("refs/actors/pull-requests/1").is_err());
    assert_eq!(
        publisher.reconcile(&intent.operation)?.payload.operation,
        intent.operation
    );
    Ok(())
}

#[test]
fn unresolved_write_is_never_retried_even_when_conflict_disappears() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let candidate = repo.stage(&review, now, patch)?;
    let (build, host, test) = evidence::simulated(&candidate, &review, now)?;
    let report = serde_json::to_vec(&test)?;
    let reviewer = evidence::ephemeral()?;
    let publisher = Publisher::new(
        &repo,
        "user/reviewer".into(),
        reviewer.verifying_key(),
        host.verifying_key(),
    )?;
    let intent = publisher.preview(
        &review,
        &candidate,
        &build,
        &report,
        Action::CreateBranch,
        now,
    )?;
    let approval = Signed::issue(intent.clone(), APPROVAL_DOMAIN, &reviewer)?;
    let send = || publisher.send(&review, &candidate, &build, &report, &approval, now);
    let branch = &intent.target.branch;
    repo.git
        .run(&["update-ref", branch, &candidate.base, EMPTY], &[], None)?;
    assert!(send().is_err());
    assert!(publisher.reconcile(&intent.operation).is_err());
    repo.git
        .run(&["update-ref", "-d", branch, &candidate.base], &[], None)?;
    assert!(send().is_err());
    assert!(publisher.reconcile(&intent.operation).is_err());
    assert!(repo.git.tip(branch).is_err());
    Ok(())
}

#[test]
fn wrong_head_and_exhausted_ceiling_block_pull_request() -> Result<()> {
    let (path, pin) = installed_git();
    let (mut review, files, patch) = fixture();
    review.ceiling_micros = 10;
    let now = review.binding.expires_at - 30;
    let repo = Disposable::create(&path, &pin, files, &review)?;
    let candidate = repo.stage(&review, now, patch)?;
    let (build, host, test) = evidence::simulated(&candidate, &review, now)?;
    let report = serde_json::to_vec(&test)?;
    let reviewer = evidence::ephemeral()?;
    let publisher = Publisher::new(
        &repo,
        "user/reviewer".into(),
        reviewer.verifying_key(),
        host.verifying_key(),
    )?;
    let preview = |action| publisher.preview(&review, &candidate, &build, &report, action, now);
    let send = |intent| {
        publisher.send(
            &review,
            &candidate,
            &build,
            &report,
            &Signed::issue(intent, APPROVAL_DOMAIN, &reviewer)?,
            now,
        )
    };
    let branch = send(preview(Action::CreateBranch)?)?.payload.target.branch;
    // Build costs 8, branch costs 1 and PR would cost 2.
    let open = preview(Action::OpenPullRequest)?;
    assert_eq!(
        send(open).unwrap_err().to_string(),
        "shared_budget_exhausted"
    );
    repo.git.run(
        &["update-ref", &branch, &candidate.base, &candidate.head],
        &[],
        None,
    )?;
    assert!(preview(Action::OpenPullRequest).is_err());
    assert!(repo.git.tip("refs/actors/pull-requests/1").is_err());
    Ok(())
}

#[test]
fn fake_forge_rejects_an_unenrolled_connector() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let candidate = repo.stage(&review, now, patch)?;
    let forged = forge::Forge::new(evidence::ephemeral()?.verifying_key())?;
    let pin = digest(&candidate)?;
    let target = Target {
        repository: candidate.repository,
        base: candidate.base,
        head: candidate.head,
        candidate: pin.clone(),
        branch: format!("refs/heads/agent/{pin}"),
        action: Action::CreateBranch,
        branch_receipt: None,
    };
    let receipt = Receipt {
        operation: target.operation()?,
        target: target.clone(),
        approval: digest(&"unapproved")?,
        pull_request: None,
    };
    assert!(
        forged
            .call(&repo, &evidence::ephemeral()?, receipt, false, false)
            .is_err()
    );
    assert!(repo.git.tip(&target.branch).is_err());
    Ok(())
}

#[test]
fn revoked_review_fences_reads_edits_and_preview_across_reconnect() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let candidate = repo.stage(&review, now, patch.clone())?;
    let (build, host, test) = evidence::simulated(&candidate, &review, now)?;
    let report = serde_json::to_vec(&test)?;
    let reviewer = evidence::ephemeral()?;
    let connect = |name: &str, key, host| Publisher::new(&repo, name.into(), key, host);
    let owner = reviewer.verifying_key();
    let supervisor = host.verifying_key();
    connect("user/reviewer", owner, supervisor)?.revoke()?;
    let client = connect("user/reviewer", owner, supervisor)?;
    assert!(connect("user/other", owner, supervisor).is_err());
    let invalid = evidence::ephemeral()?.verifying_key();
    assert!(connect("user/reviewer", invalid, supervisor).is_err());
    assert!(connect("user/reviewer", owner, invalid).is_err());
    assert!(repo.snapshot(&review, now).is_err());
    assert!(repo.stage(&review, now, patch).is_err());
    assert!(
        client
            .preview(
                &review,
                &candidate,
                &build,
                &report,
                Action::CreateBranch,
                now
            )
            .is_err()
    );
    fs::remove_file(repo.git.root().join("publication.sqlite"))?;
    assert!(repo.snapshot(&review, now).is_err());
    assert!(!repo.git.root().join("publication.sqlite").exists());
    Ok(())
}

#[test]
fn altered_cached_receipt_is_rejected_before_pull_request_issue() -> Result<()> {
    let (repo, review, patch, now) = setup()?;
    let candidate = repo.stage(&review, now, patch)?;
    let (build, host, test) = evidence::simulated(&candidate, &review, now)?;
    let report = serde_json::to_vec(&test)?;
    let reviewer = evidence::ephemeral()?;
    let connect = || {
        Publisher::new(
            &repo,
            "user/reviewer".into(),
            reviewer.verifying_key(),
            host.verifying_key(),
        )
    };
    let mut proof = {
        let session = connect()?;
        let intent = session.preview(
            &review,
            &candidate,
            &build,
            &report,
            Action::CreateBranch,
            now,
        )?;
        let signed = Signed::issue(intent, APPROVAL_DOMAIN, &reviewer)?;
        session.send(&review, &candidate, &build, &report, &signed, now)?
    };
    let client = connect()?;
    let operation = &proof.payload.operation;
    assert_eq!(client.reconcile(operation)?.payload, proof.payload);
    proof.signature = "0".repeat(128);
    let db = repo.db()?;
    db.execute(
        "UPDATE operations SET receipt=?1 WHERE operation=?2",
        rusqlite::params![serde_json::to_vec(&proof)?, operation],
    )?;
    assert!(
        client
            .preview(
                &review,
                &candidate,
                &build,
                &report,
                Action::OpenPullRequest,
                now
            )
            .is_err()
    );
    let count: i64 = db.query_row("SELECT count(*) FROM operations", [], |row| row.get(0))?;
    assert_eq!(count, 1);
    assert!(repo.git.tip("refs/actors/pull-requests/1").is_err());
    Ok(())
}
