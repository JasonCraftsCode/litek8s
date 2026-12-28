//! Optional cluster-side release boundary. Host this under the cluster
//! administrator, with its own private database, never in the coordinator.
//! The adapter consumes previously authenticated identities and fresh local
//! observations. There is deliberately no Helm storage, list-all, shell,
//! workload credential or arbitrary manifest interface here.
//!
//! One owner serializes grant changes, policy invalidations, watch delivery
//! and issue. The host must feed invalidations before admitting more work.
//! A real executor also needs admission fences covering the exact plan until
//! completion. Keep the profile disabled if that cannot be established.

use crate::contract::digest;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Weak},
};

mod lifecycle;
pub mod live;
pub use lifecycle::*;

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Installation {
    pub cluster_uid: String,
    pub namespace_uid: String,
    pub release: String,
    pub installation_uid: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    None,
    ReadOnly,
    FullControl,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub tenant: String,
    pub target: Installation,
    pub owner: String,
    pub level: Level,
    pub expires_at: u64,
    pub revision: u64,
}

/// Constructed by the trusted authentication layer. A matching subject on
/// the actor service or runner interface never confers administrator rights.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Peer {
    ClusterAdmin(String),
    Actor { tenant: String, subject: String },
    Executor(String),
    Runner,
}

pub struct Site {
    pub cluster_uid: String,
    pub runner_namespace_uid: String,
    pub administrator: String,
    pub executor: String,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    Healthy,
    Progressing,
    Degraded,
    Unknown,
}

/// The complete allowlist for actor-facing data. No arbitrary annotations,
/// status text, manifest, storage records, hook output or Helm values.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Status {
    pub release: String,
    pub revision: u64,
    pub health: Health,
}

pub struct Observation {
    pub target: Installation,
    pub revision: u64,
    pub health: Health,
    pub continuity_verified: bool,
    pub valid_until: u64,
}

/// All lookups must be local, trusted and bounded. A missing or stale fact
/// cannot be replaced with a name, label, prior positive answer or login.
pub trait Evidence {
    fn observe(&self, target: &Installation) -> Option<Observation>;
    fn accepted_owner(&self, grant: &Grant, now: u64) -> bool;
    fn read_until(&self, peer: &Peer, grant: &Grant, now: u64) -> Option<u64>;
    fn impact(&self, change: &Change) -> Option<Impact>;
    fn approval(
        &self,
        peer: &Peer,
        grant: &Grant,
        change: &Change,
        digest: &str,
        now: u64,
    ) -> Option<Approval>;
}

struct Cached {
    status: Status,
    revision: u64,
    expires_at: u64,
    active: Arc<()>,
}

/// A revocable cursor, never a queue of previously authorized results.
/// Every delivery must use Adapter::poll. The deadline is an independent
/// upper bound even while the adapter is disconnected.
pub struct Stream {
    peer: Peer,
    target: Installation,
    active: Weak<()>,
    expires_at: u64,
}
impl Stream {
    pub fn closed(&self, now: u64) -> bool {
        now >= self.expires_at || self.active.upgrade().is_none()
    }
}

pub struct Adapter<E> {
    site: Site,
    evidence: E,
    db: Connection,
    cache: HashMap<(Peer, Installation), Cached>,
}

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && !s.contains(char::is_control)
        && !s.contains(char::is_whitespace)
}

fn load(db: &Connection, tenant: &str, target: &Installation) -> Result<Option<Grant>> {
    let encoded: Option<String> = db
        .query_row(
            "SELECT body FROM grants WHERE tenant=?1 AND target=?2",
            params![tenant, digest(target)?],
            |row| row.get(0),
        )
        .optional()?;
    let grant: Option<Grant> = encoded.map(|s| serde_json::from_str(&s)).transpose()?;
    ensure!(
        grant
            .as_ref()
            .is_none_or(|g| g.tenant == tenant && g.target == *target),
        "invalid_grant"
    );
    Ok(grant)
}

fn observe(source: &impl Evidence, target: &Installation, now: u64) -> Option<Observation> {
    source.observe(target).filter(|o| {
        o.target == *target && o.continuity_verified && o.valid_until > now && o.revision > 0
    })
}

impl<E: Evidence> Adapter<E> {
    pub fn open(path: &Path, site: Site, evidence: E) -> Result<Self> {
        ensure!(
            id(&site.administrator)
                && id(&site.executor)
                && site.administrator != site.executor
                && id(&site.cluster_uid)
                && id(&site.runner_namespace_uid),
            "invalid_helm_site"
        );
        let db = Connection::open(path).context("open cluster release grants")?;
        db.execute_batch(include_str!("schema.sql"))
            .context("migrate cluster release grants")?;
        db.execute(
            "INSERT INTO site(singleton,cluster_uid) VALUES(1,?1) ON CONFLICT DO NOTHING",
            params![site.cluster_uid],
        )?;
        let cluster: String =
            db.query_row("SELECT cluster_uid FROM site WHERE singleton=1", [], |r| {
                r.get(0)
            })?;
        ensure!(site.cluster_uid == cluster, "wrong_cluster_journal");
        Ok(Self {
            site,
            evidence,
            db,
            cache: HashMap::new(),
        })
    }

    fn administrator(&self, peer: &Peer) -> Result<()> {
        ensure!(
            matches!(peer,Peer::ClusterAdmin(name) if name==&self.site.administrator),
            "administrator_required"
        );
        Ok(())
    }

    /// Compare-and-swap against the previous grant revision. Removal creates
    /// a tombstone, even when the target no longer exists. No Helm operation
    /// is constructed on this path.
    pub fn set(&mut self, peer: &Peer, grant: &Grant, reason: &str, now: u64) -> Result<()> {
        self.administrator(peer)?;
        let target = &grant.target;
        ensure!(
            target.cluster_uid == self.site.cluster_uid
                && target.namespace_uid != self.site.runner_namespace_uid
                && id(&target.namespace_uid)
                && id(&target.installation_uid)
                && id(&target.release)
                && id(&grant.tenant)
                && !reason.trim().is_empty()
                && reason.len() <= 256,
            "invalid_selection"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior = load(&tx, &grant.tenant, target)?;
        let previous = prior.as_ref().map_or(0, |g| g.revision);
        ensure!(
            previous.checked_add(1) == Some(grant.revision),
            "stale_grant_revision"
        );
        if grant.level != Level::None {
            ensure!(
                grant.expires_at > now && observe(&self.evidence, target, now).is_some(),
                "unverified_installation"
            );
            if grant.level == Level::FullControl {
                ensure!(
                    id(&grant.owner) && self.evidence.accepted_owner(grant, now),
                    "accepted_owner_required"
                );
            }
        }
        let key = digest(target)?;
        let encoded = serde_json::to_string(grant)?;
        tx.execute(
            "INSERT INTO grants(tenant,target,body) VALUES(?1,?2,?3)
            ON CONFLICT(tenant,target) DO UPDATE SET body=excluded.body",
            params![grant.tenant, key, encoded],
        )?;
        let event = serde_json::json!({"administrator":self.site.administrator,"before":prior,"after":grant,"reason":reason});
        tx.execute(
            "INSERT INTO audit(at,event) VALUES(?1,?2)",
            params![i64::try_from(now)?, event.to_string()],
        )?;
        tx.commit()?;
        self.invalidate(target);
        Ok(())
    }

    /// Called on loss of policy, identity or installation continuity, even
    /// when the next actor read is still queued.
    pub fn invalidate(&mut self, target: &Installation) {
        self.cache
            .retain(|(_, installation), _| installation != target);
    }

    pub fn expire(&mut self, now: u64) {
        self.cache.retain(|_, v| v.expires_at > now);
    }

    fn visible(&self, peer: &Peer, target: &Installation, now: u64) -> Result<Option<Cached>> {
        let Peer::Actor { tenant, subject } = peer else {
            return Ok(None);
        };
        if !id(subject)
            || target.cluster_uid != self.site.cluster_uid
            || target.namespace_uid == self.site.runner_namespace_uid
        {
            return Ok(None);
        }
        // Check both layers before probing cluster-side status. An absent
        // grant costs the same whether or not the release exists.
        let Some(grant) = load(&self.db, tenant, target)?
            .filter(|g| g.level != Level::None && g.expires_at > now)
        else {
            return Ok(None);
        };
        if grant.level == Level::FullControl && !self.evidence.accepted_owner(&grant, now) {
            return Ok(None);
        }
        let Some(until) = self
            .evidence
            .read_until(peer, &grant, now)
            .filter(|until| *until > now)
        else {
            return Ok(None);
        };
        let Some(observed) = observe(&self.evidence, target, now) else {
            return Ok(None);
        };
        Ok(Some(Cached {
            status: Status {
                release: target.release.clone(),
                revision: observed.revision,
                health: observed.health,
            },
            revision: grant.revision,
            expires_at: until.min(grant.expires_at).min(observed.valid_until),
            active: Arc::new(()),
        }))
    }

    pub fn status(
        &mut self,
        peer: &Peer,
        target: &Installation,
        now: u64,
    ) -> Result<Option<Status>> {
        self.expire(now);
        let key = (peer.clone(), target.clone());
        let current = self.visible(peer, target, now);
        let old = self.cache.remove(&key);
        let Some(mut entry) = current? else {
            return Ok(None);
        };
        if let Some(previous) =
            old.filter(|old| old.revision == entry.revision && old.expires_at <= entry.expires_at)
        {
            entry.active = previous.active;
        }
        let status = entry.status.clone();
        self.cache.insert(key, entry);
        Ok(Some(status))
    }

    pub fn watch(
        &mut self,
        peer: &Peer,
        target: &Installation,
        now: u64,
    ) -> Result<Option<Stream>> {
        if self.status(peer, target, now)?.is_none() {
            return Ok(None);
        }
        let key = (peer.clone(), target.clone());
        let entry = self.cache.get(&key).context("view_evicted")?;
        Ok(Some(Stream {
            peer: key.0,
            target: key.1,
            active: Arc::downgrade(&entry.active),
            expires_at: entry.expires_at,
        }))
    }

    pub fn poll(&mut self, peer: &Peer, stream: &Stream, now: u64) -> Result<Option<Status>> {
        self.expire(now);
        if peer != &stream.peer || stream.closed(now) {
            return Ok(None);
        }
        let current = self.status(&stream.peer, &stream.target, now)?;
        Ok(current.filter(|_| !stream.closed(now)))
    }

    pub fn audit(&self, peer: &Peer) -> Result<Vec<(i64, String)>> {
        self.administrator(peer)?;
        let mut select = self
            .db
            .prepare("SELECT at,event FROM audit ORDER BY sequence")?;
        Ok(select
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests;
