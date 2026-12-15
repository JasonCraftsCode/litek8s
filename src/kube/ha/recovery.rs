//! Snapshot publication barriers for recovery and one-time cluster seeding.
use super::*;
use anyhow::ensure;
use std::fs::File;

pub(super) fn member_id(path: &Path) -> Result<Option<u64>> {
    match std::fs::read_to_string(path) {
        Ok(value) => Ok(Some(
            value
                .trim()
                .parse()
                .with_context(|| format!("invalid member ID in {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl Cluster {
    /// A blank replicated entry defines a fresh, committed consistency
    /// point without changing object revisions. OpenRaft requires strictly
    /// increasing snapshot indexes, even on a completely idle cluster.
    async fn fresh_snapshot(&self) -> Result<u64> {
        let barrier = self
            .raft
            .client_write(Entry::new(LogId::default(), EntryPayload::Blank))
            .await?
            .log_id;
        loop {
            let metrics = self.raft.metrics().borrow().clone();
            metrics.running_state?;
            ensure!(
                metrics.current_leader == Some(self.id) && metrics.current_term == barrier.leader_id.term,
                "leadership changed during snapshot"
            );
            if let Some(applied) = metrics.snapshot.filter(|s| s.index >= barrier.index) {
                let (_, index, counted) =
                    sm::snapshot_stamp(&self.raft_dir.join("snapshots"))?.context("missing published snapshot")?;
                ensure!(
                    counted && index.is_some_and(|i| i >= applied.index),
                    "incomplete snapshot"
                );
                return Ok(applied.index);
            }
            // OpenRaft coalesces triggers while another snapshot is running.
            // If that snapshot predates the barrier, request the next one once
            // metrics confirm that the in-flight snapshot has completed.
            // A commit at the automatic threshold already queued a
            // snapshot. Avoid a second trigger for the same index.
            let next = metrics.snapshot.map_or(0, |s| s.index + 1);
            let automatic = matches!(self.raft.config().snapshot_policy,
                SnapshotPolicy::LogsSinceLast(n) if barrier.index + 1 >= next + n);
            if !automatic {
                self.raft.trigger().snapshot().await?;
            }
            self.raft
                .wait(Some(Duration::from_secs(90)))
                .metrics(|m| m.snapshot != metrics.snapshot, "publish the recovery snapshot")
                .await?;
        }
    }

    /// Restored objects have no corresponding log entries. New learners
    /// must install the indexed snapshot instead of replaying an empty log.
    pub(super) async fn finish_seed(&self) -> Result<()> {
        let index = self.fresh_snapshot().await?;
        self.raft.trigger().purge_log(index).await?;
        self.raft
            .wait(Some(READ_TIMEOUT))
            .metrics(
                |m| m.purged.is_some_and(|purged| purged.index >= index),
                "purge the bootstrap log",
            )
            .await?;
        // The flusher persists purge progress after updating Raft metrics.
        // Never discard the retry marker before both barriers are durable.
        let log = self.raft_dir.join("log");
        let path = log.join("purged.json");
        while log::read_json::<LogId<u64>>(&path)?.is_none_or(|p| p.index < index) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        File::open(&log)?.sync_all()?;
        std::fs::remove_file(self.raft_dir.join("seed-pending"))?;
        File::open(&self.raft_dir)?.sync_all()?;
        Ok(())
    }

    /// Only an authorized administrator on the encrypted API listener may
    /// request a snapshot. This endpoint never returns the contents.
    pub(super) async fn snapshot_request(
        &self,
        state: &Arc<ApiState>,
        parts: &hyper::http::request::Parts,
        conn: &crate::kube::authn::Conn,
        raft_listener: bool,
    ) -> Response<Body> {
        if !conn.encrypted || raft_listener || conn.peer.is_some() {
            return error(
                StatusCode::UNAUTHORIZED,
                "snapshot requires an administrative API credential over TLS",
            );
        }
        let Some(user) = crate::kube::authn::authenticate(state, &parts.headers, conn)
            .await
            .ok()
            .flatten()
        else {
            return error(StatusCode::UNAUTHORIZED, "invalid administrative API credential");
        };
        if !self.is_leader() {
            return not_leader(self);
        }
        if self.read_barrier().await.is_err() {
            return error(StatusCode::SERVICE_UNAVAILABLE, "cannot confirm snapshot privileges");
        }
        let attrs = crate::kube::rbac::Attributes::non_resource("post", parts.uri.path());
        if !state.rbac.policy(state).authorize(&user, &attrs).allowed {
            return error(StatusCode::FORBIDDEN, "snapshot requires administrative authorization");
        }
        let Ok(_guard) = self.membership_lock.try_lock() else {
            return error(
                StatusCode::CONFLICT,
                "a membership change or another snapshot is in progress",
            );
        };
        match tokio::time::timeout(Duration::from_secs(90), self.fresh_snapshot()).await {
            Ok(Ok(index)) => json_reply(StatusCode::OK, &json!({"member": self.name, "raft_index": index})),
            Ok(Err(e)) => error(StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")),
            Err(_) => error(
                StatusCode::GATEWAY_TIMEOUT,
                "timed out waiting for a fresh recovery snapshot",
            ),
        }
    }
}
