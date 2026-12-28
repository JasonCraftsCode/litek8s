use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::{
    Operation, Owner, Run,
    workflow::{ACTUAL, Phase, digest},
};
use crate::kube::ha::log::{read_json, write_json_atomic};

const CONCURRENCY: usize = 2;

pub(super) struct Journal {
    dir: PathBuf,
    _lock: File,
}

impl Journal {
    pub fn open(root: &Path, owner: &Owner) -> Result<Self> {
        let scope = digest(&json!([owner.cluster_uid, owner.namespace_uid]));
        let dir = root.join(scope);
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let lock = File::options().create(true).read(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(dir.join("lock"))?;
        lock.lock()?;
        Ok(Self { dir, _lock: lock })
    }

    pub fn save(&self, run: &Run) -> Result<()> {
        write_json_atomic(&self.dir.join(format!("{}.run", run.run_id)), run, true).context("persist agent run")
    }

    pub fn load(&self, owner: &Owner, id: &str) -> Result<Run> {
        ensure!(crate::kube::cel::lib::is_uuid(id), "invalid run ID");
        let run: Run = read_json(&self.dir.join(format!("{id}.run")))?.context("run not found")?;
        ensure!(run.owner == *owner && run.run_id == id, "run not found");
        Ok(run)
    }

    pub fn enqueue(&self, run: &Run, now: i64) -> Result<Value> {
        ensure!(now < run.deadline, "deadline exceeded during admission");
        let mut active = 0;
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "run") {
                let mut other: Run = read_json(&path)?.context("missing run")?;
                other.expire(now);
                if !other.terminal() || (other.live.is_some() && other.cleanup_pending) {
                    active += 1;
                }
            }
        }
        ensure!(active < CONCURRENCY, "namespace concurrency limit reached");
        self.save(run)?;
        Ok(run.status())
    }

    fn sandbox(&self, attempt: &str) -> PathBuf {
        self.dir.join(format!("{attempt}.sandbox"))
    }

    fn cleanup(&self, run: &mut Run) -> Result<()> {
        for attempt in run.prior_attempts.iter().chain([&run.attempt_id]) {
            match fs::remove_file(self.sandbox(attempt)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        run.cleanup_pending = false;
        run.events.push("mock workspace, network and identity removed".into());
        Ok(())
    }

    fn step(&self, run: &mut Run, attempt: &str, now: i64) -> Result<()> {
        use Phase::*;
        // The receipt belongs to the mock provider. Its write and the
        // workflow's acknowledgement are deliberately separate commits.
        let receipt = self.dir.join(format!("{}.receipt", run.operation_id));
        match run.phase {
            Queued => {
                write_json_atomic(
                    &self.sandbox(attempt),
                    &json!({
                        "workspace":"emptyDir", "network":"gateway-only", "identity":attempt,
                    }),
                    true,
                )?;
                run.phase = Running;
                run.events.push("mock worker started".into());
            }
            Running if run.approved.is_none() => {
                run.phase = WaitingForApproval;
                run.events.push("waiting for approval".into());
            }
            Running if run.reserved.is_none() => {
                run.reserve(attempt, now, true)?;
                self.save(run)?;
                run.check_lease(attempt, now)?;
                ensure!(!receipt.try_exists()?, "operation already dispatched");
                write_json_atomic(&receipt, &ACTUAL, true)?;
                run.events.push("provider response lost, reconcile by operation ID".into());
            }
            Running => {
                run.reconcile(read_json(&receipt)?)?;
                if run.phase == Running {
                    run.finish(attempt, now)?;
                }
            }
            WaitingForApproval => bail!("approve the operation in the CLI first"),
            Review => bail!("outcome unknown, manual review required"),
            Cancelling | Expired | Succeeded | Failed | Cancelled => {
                if run.reserved.is_some() {
                    run.reconcile(read_json(&receipt)?)?;
                }
                if run.phase == Cancelling {
                    run.phase = Cancelled;
                }
                // The terminal record is durable even if deletion fails.
                self.save(run)?;
                if run.cleanup_pending {
                    self.cleanup(run)?;
                }
            }
        }
        Ok(())
    }

    pub fn apply(&self, owner: &Owner, op: Operation, new: Option<Run>, now: i64) -> Result<Value> {
        use Operation::*;
        let Some(id) = op.id() else {
            return self.enqueue(&new.context("missing admission")?, now);
        };
        let mut run = self.load(owner, id)?;
        ensure!(run.live.is_none(), "live Jobs require the Kubernetes client");
        // Once observed, expiry stays fenced even if the wall clock moves back.
        let previous = run.phase;
        run.expire(now);
        if previous != run.phase {
            self.save(&run)?;
        }
        match op {
            Start(_) => unreachable!(),
            Status { .. } => return Ok(run.status()),
            Logs { .. } => return Ok(json!({"run_id":id,"lines":run.events})),
            Template { .. } => return Ok(run.template()),
            Export { .. } => return run.export(),
            Cancel { .. } => run.cancel(),
            Approve { approval_digest, .. } => run.approve(&approval_digest, now)?,
            Step { ref attempt_id, .. } | Retry { ref attempt_id, .. } => {
                ensure!(run.attempt_id == *attempt_id, "stale attempt");
                if matches!(op, Retry { .. }) {
                    run.retry(now)?;
                } else {
                    self.step(&mut run, attempt_id, now)?;
                }
            }
        }
        self.save(&run)?;
        Ok(run.status())
    }
}
