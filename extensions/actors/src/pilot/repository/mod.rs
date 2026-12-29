//! Opt-in connector for a private, disposable bare repository. The worker
//! receives a filtered snapshot, never a Git path, executable or credential.
mod evidence;
mod forge;
mod git;
mod handoff;
pub use handoff::stage;
pub use kvm::snapshot;
pub mod kvm;
pub mod publication;
pub use forge::{Action, Receipt, Target};

use crate::{
    contract::digest,
    environment::{Binding, demo_binding},
    harness::workspace::{Patch, Workspace, validate_path},
};
use anyhow::{Result, ensure};
use git::{EMPTY, Git, MAIN};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::OnceLock,
};

/// Deterministic stock fixture. The snapshot command also verifies both
/// pins against the checked Git installation before releasing any files.
pub const STOCK_BASE: &str = "fcf76b04b589ef68a1c7da90818fbea99933a599";
pub const STOCK_SNAPSHOT: &str =
    "sha256:9cf119f62ff023485affa951a37e6f40e31329a7c28d48f54f7da91b775fae79";

pub fn stock_repository() -> Value {
    json!({"id":super::REPO,"base":STOCK_BASE,"snapshotDigest":STOCK_SNAPSHOT})
}

pub fn stock_test_scope() -> Value {
    json!({"recipe":"rust-test@3","target":"x86_64-unknown-linux-musl",
        "dependencies":"vendored-test-dependencies@9","execution":"separateOfflineApproval"})
}

/// The coordinator resolves this grant from the current authenticated owner.
/// Its exact binding includes the payer, attempt, expiry and both revisions.
#[derive(Debug, Clone, Serialize)]
pub struct Review {
    pub binding: Binding,
    pub model_route: String,
    pub ceiling_micros: u64,
    pub readable: BTreeSet<String>,
    pub editable: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub repository: String,
    pub base: String,
    pub head: String,
    pub grant: String,
    pub patch: Patch,
    pub offset: usize,
    pub original_sha256: String,
    pub proposed_sha256: String,
}

/// The only constructor enrolls an empty private remote and seeds approved
/// regular files. There is deliberately no general-purpose "open" by path.
pub struct Disposable {
    git: Git,
    repository: String,
    base: String,
    grant: String,
    // Test identities remain with the private remote across client loss.
    publication: OnceLock<publication::Identities>,
}

impl Disposable {
    pub fn create(
        executable: &Path,
        pin: &str,
        files: BTreeMap<String, String>,
        review: &Review,
    ) -> Result<Self> {
        ensure!(
            !review.readable.is_empty()
                && review.editable.is_subset(&review.readable)
                && review.readable.iter().all(|name| files.contains_key(name))
                && review.ceiling_micros > 0
                && !review.model_route.is_empty()
                && !review.binding.owner.is_empty()
                && !review.binding.budget.is_empty(),
            "invalid_repository_review"
        );
        for path in files.keys() {
            validate_path(path)?;
            ensure!(
                !path.split('/').any(|s| s.eq_ignore_ascii_case(".git")),
                "invalid_path"
            );
        }
        Workspace::new(&review.binding, files.clone())?;
        let git = Git::new(executable, pin)?;
        let base = git.commit(None, files.iter().map(|(k, v)| (k.as_str(), v.as_str())))?;
        git.run(&["update-ref", MAIN, &base, EMPTY], &[], None)?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("repository_entropy"))?;
        let repository = hex::encode(nonce);
        let grant = digest(&(&repository, &base, review))?;
        let db = rusqlite::Connection::open(git.root().join("publication.sqlite"))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.execute_batch(
            "CREATE TABLE authorization(
                grant_id TEXT PRIMARY KEY, revoked INTEGER NOT NULL CHECK(revoked IN (0,1))
            ) STRICT;
            CREATE TABLE operations(
                operation TEXT PRIMARY KEY, approval TEXT UNIQUE NOT NULL, expected BLOB NOT NULL,
                receipt BLOB, reserved INTEGER NOT NULL CHECK(reserved>0)
            ) STRICT;",
        )?;
        db.execute("INSERT INTO authorization VALUES (?,0)", [&grant])?;
        Ok(Self {
            git,
            publication: OnceLock::new(),
            repository,
            base,
            grant,
        })
    }

    fn db(&self) -> Result<rusqlite::Connection> {
        // Never recreate a lost journal with a fresh grant or empty holds.
        let db = rusqlite::Connection::open_with_flags(
            self.git.root().join("publication.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(db)
    }

    fn active(&self, db: &rusqlite::Connection) -> Result<()> {
        ensure!(
            db.prepare("SELECT 1 FROM authorization WHERE grant_id=? AND revoked=0")?
                .exists([&self.grant])?,
            "grant_revoked"
        );
        Ok(())
    }

    /// Fence snapshot reads, candidate creation and new publications together.
    /// Read-only recovery for an already issued operation remains available.
    pub fn revoke(&self) -> Result<()> {
        ensure!(
            self.db()?.execute(
                "UPDATE authorization SET revoked=1 WHERE grant_id=?",
                [&self.grant]
            )? == 1,
            "missing_authorization"
        );
        Ok(())
    }

    fn check(&self, current: &Review, now: i64) -> Result<()> {
        ensure!(
            now < current.binding.expires_at
                && digest(&(&self.repository, &self.base, current))? == self.grant,
            "review_stale"
        );
        self.active(&self.db()?)?;
        ensure!(self.git.tip(MAIN)? == self.base, "base_changed");
        Ok(())
    }

    pub fn snapshot(&self, current: &Review, now: i64) -> Result<Workspace> {
        self.check(current, now)?;
        let mut files = BTreeMap::new();
        for name in &current.readable {
            files.insert(name.clone(), self.git.file(&self.base, name)?);
        }
        self.check(current, now)?;
        Workspace::new(&current.binding, files)
    }

    /// Build one immutable commit without updating any ref. Regenerating it
    /// from the approved blob also provides an independent publication check.
    pub fn stage(&self, current: &Review, now: i64, patch: Patch) -> Result<Candidate> {
        ensure!(current.editable.contains(&patch.path), "edit_denied");
        let mut workspace = self.snapshot(current, now)?;
        workspace.propose(patch.clone())?;
        let before = workspace.read(&patch.path)?;
        let offset = before.find(&patch.before).expect("validated exact edit");
        let after = before.replacen(&patch.before, &patch.after, 1);
        let head = self
            .git
            .commit(Some(&self.base), [(patch.path.as_str(), after.as_str())])?;
        self.check(current, now)?;
        Ok(Candidate {
            repository: self.repository.clone(),
            base: self.base.clone(),
            head,
            grant: self.grant.clone(),
            offset,
            original_sha256: hex::encode(Sha256::digest(before.as_bytes())),
            proposed_sha256: hex::encode(Sha256::digest(after.as_bytes())),
            patch,
        })
    }
}

fn fixture() -> (Review, BTreeMap<String, String>, Patch) {
    let files = BTreeMap::from([
        ("src/lib.rs".into(), "pub const STOCK: u8 = 2;\n".into()),
        ("tests/stock.rs".into(), "assert_eq!(STOCK, 3);\n".into()),
        ("private.txt".into(), "excluded\n".into()),
    ]);
    let review = Review {
        binding: demo_binding(),
        model_route: "scripted/review@1".into(),
        ceiling_micros: 200,
        readable: BTreeSet::from(["src/lib.rs".into(), "tests/stock.rs".into()]),
        editable: BTreeSet::from(["src/lib.rs".into()]),
    };
    let patch = Patch {
        path: "src/lib.rs".into(),
        before: "= 2;".into(),
        after: "= 3;".into(),
    };
    (review, files, patch)
}

pub fn trial(git: &Path, git_sha256: &str) -> Result<Value> {
    let (review, files, patch) = fixture();
    let now = review.binding.expires_at - 300;
    let repo = Disposable::create(git, git_sha256, files, &review)?;
    let snapshot = repo.snapshot(&review, now)?;
    ensure!(snapshot.read("private.txt").is_err(), "unapproved_read");
    let candidate = repo.stage(&review, now, patch)?;
    let (assignment, supervisor, report) = evidence::simulated(&candidate, &review, now)?;
    assignment.verify(
        &serde_json::to_vec(&report)?,
        &supervisor.verifying_key(),
        now,
    )?;
    let publication = publication::simulate_lost_responses(
        &repo,
        &review,
        &candidate,
        &assignment,
        &serde_json::to_vec(&report)?,
        supervisor.verifying_key(),
        || now,
    )?;
    Ok(
        json!({"publication":publication,"offlineTest":{"source":"simulated","runtimeQualified":false,"assignment":assignment,"report":report},"mode":"disposable","review":review,"candidate":candidate,"snapshot":snapshot.base(),
        "livePublication":false,"projectCodeExecuted":false}),
    )
}

#[cfg(test)]
mod tests;
