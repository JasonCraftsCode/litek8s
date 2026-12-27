//! Planned transfer without removing a voter or rewriting membership.
//! OpenRaft 0.9 has no TimeoutNow. Let the old lease expire normally,
//! then ask one caught-up voter to campaign before the randomized timeout.
//! Raft still decides the outcome. Another winner is a failed maintenance
//! step, never permission to take a member offline.

use super::*;
use anyhow::ensure;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Transfer {
    pub leader: u64,
    pub term: u64,
    pub target: u64,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Campaign {
    transfer: Transfer,
    index: u64,
    start: bool,
}

// Dropping the HTTP task, an RPC timeout or a failed election must all
// restore normal Raft operation, including a future term on this server.
pub(super) struct Drain<'a>(&'a Cluster);
impl Drop for Drain<'_> {
    fn drop(&mut self) {
        self.0.raft.runtime_config().heartbeat(true);
        // Serialize with shutdown's send_replace. Dropping a cancelled
        // handoff must never reopen a member that is already stopping.
        self.0.draining.send_modify(|draining| {
            *draining = self.0.stopping.load(Ordering::Acquire);
        });
    }
}

impl Cluster {
    pub(crate) fn drain_signal(&self) -> watch::Receiver<bool> {
        self.draining.subscribe()
    }

    pub(super) fn transfer_permit(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, String> {
        let busy = || "leadership handoff in progress".to_string();
        let permit = self.transfer_gate.try_read().map_err(|_| busy())?;
        if *self.draining.borrow() {
            return Err(busy());
        }
        Ok(permit)
    }

    pub(super) async fn drain_barrier<'a>(
        &'a self,
        _membership: &tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<(Drain<'a>, tokio::sync::RwLockWriteGuard<'a, ()>, u64)> {
        // Stop controllers and admission before choosing the boundary. No
        // guarded proposal can submit while the membership lock is held.
        // The exclusive permit also waits for local and forwarded plain
        // writes and read probes that raced the drain announcement.
        let drain = Drain(self);
        self.draining.send_replace(true);
        let exclusive = self.transfer_gate.write().await;
        // A cancelled client may already have queued its write in OpenRaft.
        // Enqueue a quorum read after it, then include the log's actual tail
        // even if the published metrics or commit index still lag that write.
        let (read, _) = self.raft.get_read_log_id().await?;
        let index = self.log.last_index().max(read.map(|id| id.index)).context("empty Raft log")?;
        ensure!(
            self.wait_applied(index, READ_TIMEOUT).await,
            "leader could not apply through {index}"
        );
        Ok((drain, exclusive, index))
    }

    pub(super) async fn handoff(&self, request: Transfer) -> Result<ClusterStatus> {
        let _membership = self
            .membership_lock
            .try_lock()
            .context("another membership change is in progress")?;
        ensure!(self.id == request.leader && request.target != self.id, "invalid handoff endpoints");
        let metrics = self.raft.metrics().borrow().clone();
        let members = metrics.membership_config.membership();
        ensure!(
            metrics.current_leader == Some(self.id) && metrics.current_term == request.term,
            "stale leader or term"
        );
        ensure!(
            members.get_joint_config().len() == 1 && members.learner_ids().next().is_none(),
            "membership is changing"
        );
        ensure!(
            members.voter_ids().count() >= 3 && members.voter_ids().any(|id| id == request.target),
            "need three voters including the requested target"
        );
        let addr = members.get_node(&request.target).context("missing successor address")?.raft_addr();
        let (_drain, _exclusive, index) = self.drain_barrier(&_membership).await?;
        let ask = |start| {
            let rpc = Campaign {
                transfer: request.clone(),
                index,
                start,
            };
            let addr = addr.clone();
            async move {
                self.peers
                    .call_json_on::<Value>(net::Lane::Raft, &addr, Method::POST, "/raft/handoff", &rpc, Duration::from_secs(3))
                    .await
            }
        };
        // Check protocol support and application before stopping heartbeats.
        ask(false).await.context("target not ready for leadership")?;
        // The successor's reply says nothing about the other followers.
        // Let their AppendEntries acknowledgements reach the leader before
        // deciding that a voter is behind. Keep heartbeats enabled during
        // the wait and stop immediately if this is no longer our term.
        let followers: Vec<_> = members.voter_ids().filter(|id| *id != self.id).collect();
        self.raft
            .wait(Some(Duration::from_secs(2)))
            .metrics(
                |m| {
                    m.current_term != request.term
                        || m.current_leader != Some(self.id)
                        || m.replication.as_ref().is_some_and(|progress| {
                            followers.iter().all(|id| {
                                progress.get(id).is_some_and(|matched| matched.is_some_and(|log| log.index >= index))
                            })
                        })
                },
                "replicate the handoff barrier to every voter",
            )
            .await
            .context("a voter has not replicated the handoff barrier")?;
        let status = self.status();
        ensure!(
            status.term == request.term
                && self.is_leader()
                && self.log.last_index() == Some(index)
                && status.servers.iter().all(|s| s.matched.is_some_and(|i| i >= index)),
            "a voter has not replicated the handoff barrier or the leader changed"
        );
        self.raft.runtime_config().heartbeat(false);
        let config = self.raft.config();
        tokio::time::sleep(Duration::from_millis(config.election_timeout_max + config.heartbeat_interval)).await;
        ensure!(
            self.leader_id() == Some(self.id) && self.status().term == request.term && self.log.last_index() == Some(index),
            "leader or log changed during drain"
        );
        ask(true).await.context("leadership campaign failed")?;
        self.raft
            .wait(Some(READ_TIMEOUT))
            .metrics(|m| m.current_term > request.term && m.current_leader.is_some(), "wait for transfer")
            .await?;
        ensure!(
            self.leader_id() == Some(request.target),
            "unexpected election winner, pause maintenance"
        );
        self.read_barrier().await.map_err(anyhow::Error::msg)?;
        let status = self.status();
        ensure!(
            status.servers.iter().any(|s| s.id == request.target && s.leader),
            "leader changed after transfer"
        );
        Ok(status)
    }

    pub(super) async fn campaign(&self, rpc: Campaign, sender: Option<u64>) -> Result<()> {
        let t = &rpc.transfer;
        if !rpc.start {
            ensure!(
                self.wait_applied(rpc.index, Duration::from_secs(2)).await,
                "target has not applied the handoff barrier"
            );
        }
        let m = self.raft.metrics().borrow().clone();
        let membership = m.membership_config.membership();
        ensure!(
            sender.is_none_or(|id| id == t.leader)
                && t.target == self.id
                && t.leader != self.id
                && m.current_leader == Some(t.leader)
                && m.current_term == t.term
                && m.state == ServerState::Follower
                && membership.voter_ids().any(|id| id == self.id)
                && membership.get_joint_config().len() == 1
                && membership.learner_ids().next().is_none(),
            "not a current transfer to this voter"
        );
        ensure!(
            m.last_applied.is_some_and(|log| log.index >= rpc.index),
            "target has not applied the handoff barrier"
        );
        if rpc.start {
            let heard = self.leader_contact.load(Ordering::Relaxed);
            ensure!(
                heard > 0 && (self.started.elapsed().as_millis() as u64).saturating_sub(heard) >= self.raft.config().election_timeout_max,
                "leader lease still active"
            );
            self.raft.trigger().elect().await?;
        }
        Ok(())
    }
}
