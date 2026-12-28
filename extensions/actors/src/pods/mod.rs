//! Cluster administrator's Pod mediator. Run exactly one instance, with a private
//! database outside the actor deployment. No actor API or MCP routes own it.
//! The backing adapter authenticates each peer and observes the actual cluster.
//! Only the mediator may retain underlying Pod access in a mixed namespace.
use crate::runner::Assignment;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::Path};
use tokio::sync::watch;

pub(crate) mod kubernetes;
mod operations;
pub use operations::{Action, Edit, Stream, View};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    None,
    ReadOnly,
    FullControl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Verb {
    Get,
    List,
    Watch,
    Patch,
    Update,
    Delete,
}

impl Access {
    pub fn verbs(self) -> &'static [Verb] {
        use Verb::*;
        match self {
            Self::None => &[],
            Self::ReadOnly => &[Get, List, Watch],
            Self::FullControl => &[Get, List, Watch, Patch, Update, Delete],
        }
    }
    fn check(self, verbs: &[Verb]) -> Result<()> {
        ensure!(
            verbs.len() == self.verbs().len() && self.verbs().iter().all(|v| verbs.contains(v)),
            "missing or excessive Pod permissions"
        );
        Ok(())
    }
}

/// A snapshot for a signed, short-lived assertion from the cluster verifier.
/// Deserializing a receipt does not authenticate it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub cluster_uid: String,
    pub namespace_uid: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub controller_uid: String,
    pub tenant: String,
    pub attempt: String,
    pub revision: u64,
    pub access: Access,
    pub verbs: Vec<Verb>,
}

impl Receipt {
    fn verify_scope(&self, a: &Assignment) -> Result<()> {
        ensure!(
            self.revision > 0
                && a.grant_revision.is_none_or(|r| self.revision == r)
                && self.access == Access::FullControl
                && self.tenant == a.tenant
                && self.attempt == a.attempt
                && self.cluster_uid == a.placement.cluster_uid
                && self.namespace_uid == a.placement.namespace_uid
                && self.namespace == a.placement.namespace
                && Some(&self.controller_uid) == a.job_uid.as_ref()
                && !self.controller_uid.is_empty()
                && !self.uid.is_empty()
                && !self.name.is_empty()
                && a.pod_uid.as_ref().is_none_or(|v| v == &self.uid)
                && a.pod_name.as_ref().is_none_or(|v| v == &self.name),
            "wrong Pod management grant"
        );
        self.access.check(&self.verbs)
    }
    pub fn verify_assignment(&self, a: &Assignment) -> Result<()> {
        self.verify_scope(a)?;
        ensure!(
            a.pod_uid.is_some() && a.pod_name.is_some() && a.grant_revision == Some(self.revision),
            "unbound assignment"
        );
        Ok(())
    }
    pub fn verify_job(&self, a: &Assignment, pod: &Value) -> Result<()> {
        self.verify_scope(a)?;
        let meta = &pod["metadata"];
        ensure!(
            meta["uid"] == self.uid
                && meta["name"] == self.name
                && meta["namespace"] == self.namespace
                && meta["deletionTimestamp"].is_null(),
            "wrong live Pod"
        );
        owner(
            pod,
            "Job",
            &format!("agent-{}", a.attempt),
            &self.controller_uid,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pod {
    pub cluster_uid: String,
    pub namespace_uid: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

impl Pod {
    /// Exactly one list or watch per selected name. Do not emit a Role rule for an empty set.
    pub fn selector(&self) -> Result<String> {
        fn label(v: &str) -> bool {
            (1..=63).contains(&v.len())
                && !v.starts_with('-')
                && !v.ends_with('-')
                && v.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        }
        ensure!(
            self.name.len() <= 253 && self.name.split('.').all(label) && label(&self.namespace),
            "invalid Pod selector"
        );
        Ok(format!("metadata.name={}", self.name))
    }
    fn key(&self) -> Result<String> {
        self.selector()?;
        ensure!(
            [
                &self.namespace,
                &self.cluster_uid,
                &self.namespace_uid,
                &self.uid
            ]
            .iter()
            .all(|v| !v.trim().is_empty()),
            "missing Pod identity"
        );
        Ok(serde_json::to_string(&(&self.cluster_uid, &self.uid))?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ownership {
    pub tenant: String,
    pub human: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Controller {
    Job,
    Deployment,
}

/// An administrator-authorized scope, independently confirmed by the assignment authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub cluster_uid: String,
    pub namespace_uid: String,
    pub namespace: String,
    pub kind: Controller,
    pub name: String,
    pub uid: String,
    pub owner: Ownership,
    pub attempt: String,
}

fn owner(obj: &Value, kind: &str, name: &str, uid: &str) -> Result<()> {
    let refs = obj["metadata"]["ownerReferences"]
        .as_array()
        .context("missing controller")?;
    ensure!(
        !name.is_empty()
            && !uid.is_empty()
            && refs.len() == 1
            && refs[0]["controller"] == true
            && refs[0]["kind"] == kind
            && refs[0]["name"] == name
            && refs[0]["uid"] == uid
            && refs[0]["apiVersion"] == if kind == "Job" { "batch/v1" } else { "apps/v1" },
        "wrong controller"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exposure {
    OverlappingBinding,
    ParentUpdate,
    ParentDelete,
    GarbageCollection,
    JobExpiry,
    ReleaseReconciliation,
    Cleanup,
    StaleAssignment,
}

/// Trusted current evidence. The adapter must check both allowed and denied
/// operations under the effective identity, including cumulative bindings.
pub struct Observation {
    pub pod: Value,
    pub replica_set: Option<Value>,
    pub verbs: Vec<Verb>,
    /// Enforcing RBAC, UID+revision mediation, stream withdrawal and no direct bypass.
    pub guarded: bool,
    pub indirect: Vec<Exposure>,
}

impl Observation {
    fn verify(&self, pod: &Pod, level: Access, scope: Option<&Scope>) -> Result<()> {
        let m = &self.pod["metadata"];
        ensure!(
            self.guarded
                && !self.indirect.contains(&Exposure::OverlappingBinding)
                && m["uid"] == pod.uid
                && m["name"] == pod.name
                && m["namespace"] == pod.namespace
                && m["deletionTimestamp"].is_null()
                && m["resourceVersion"].as_str().is_some_and(|v| !v.is_empty()),
            "Pod not safely mediated"
        );
        level.check(&self.verbs)?;
        if let Some(s) = scope {
            ensure!(
                s.cluster_uid == pod.cluster_uid
                    && s.namespace_uid == pod.namespace_uid
                    && s.namespace == pod.namespace,
                "wrong scope"
            );
            match s.kind {
                Controller::Job => owner(&self.pod, "Job", &s.name, &s.uid)?,
                Controller::Deployment => {
                    let rs = self.replica_set.as_ref().context("missing replica set")?;
                    let meta = &rs["metadata"];
                    ensure!(
                        meta["namespace"] == s.namespace && meta["deletionTimestamp"].is_null(),
                        "wrong ReplicaSet"
                    );
                    owner(
                        &self.pod,
                        "ReplicaSet",
                        meta["name"].as_str().context("missing name")?,
                        meta["uid"].as_str().context("missing UID")?,
                    )?;
                    owner(rs, "Deployment", &s.name, &s.uid)?;
                }
            }
        }
        Ok(())
    }
}

/// Authenticated worker identity and the actor on whose behalf it acts.
/// Neither field may come from the untrusted actor request.
pub struct Caller {
    pub service_account: String,
    pub actor: String,
}

pub const RUNNER: &str = "system:serviceaccount:actors-system:litek8s-actors-runner";

/// All methods run inside the trusted cluster adapter. Peer must come from the
/// authenticated transport, never from request data. Observe must verify live
/// cluster and namespace UIDs independently of the supplied selector.
pub trait Cluster {
    type Peer;
    fn administrator(&self, peer: &Self::Peer) -> Result<String>;
    fn accepted(&self, owner: &Ownership) -> Result<()>;
    fn approved(&self, scope: &Scope) -> Result<()>;
    fn observe(&self, pod: &Pod) -> Result<Observation>;
    /// Recheck caller identity, actor policy and approval of this exact change.
    /// Return a stable authenticated principal ID for dispatch fencing.
    fn authorize(&self, peer: &Self::Peer, grant: &Grant, action: &Action) -> Result<Caller>;
    /// Enforce Kubernetes admission and UID + resourceVersion preconditions.
    fn send(&self, id: i64, grant: &Grant, version: &str, edit: &Edit) -> Result<()>;
    /// Only for transports whose successful response confirms commitment.
    fn acknowledged(&self, _edit: &Edit) -> bool {
        false
    }
    /// A positive result must cover actual completion or proven non-delivery.
    fn settled(&self, id: i64, pod: &Pod) -> Result<bool>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub pod: Pod,
    pub owner: Ownership,
    pub scope: Option<Scope>,
    pub revision: u64,
    pub access: Access,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Audit {
    pub administrator: String,
    pub grant: Grant,
    pub previous: Access,
    pub reason: String,
    pub include_replicas: bool,
}

pub struct Registry<C: Cluster> {
    cluster: C,
    db: Connection,
    streams: HashMap<String, watch::Sender<bool>>,
    cache: HashMap<String, View>,
}
impl<C: Cluster> Registry<C> {
    pub fn open(path: &Path, cluster: C) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA locking_mode=EXCLUSIVE;
            PRAGMA synchronous=FULL;
            BEGIN EXCLUSIVE;
            CREATE TABLE IF NOT EXISTS scopes(body TEXT PRIMARY KEY, admin TEXT NOT NULL, cluster_uid TEXT NOT NULL, controller_uid TEXT NOT NULL, UNIQUE(cluster_uid,controller_uid));
            CREATE TABLE IF NOT EXISTS grants(id TEXT PRIMARY KEY, body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS used_approvals(nonce TEXT PRIMARY KEY, expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS history(seq INTEGER PRIMARY KEY, recorded INTEGER DEFAULT(unixepoch()), body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS edits(id INTEGER PRIMARY KEY AUTOINCREMENT, pod TEXT NOT NULL, state TEXT NOT NULL, body TEXT NOT NULL);
            COMMIT;")?;
        Ok(Self {
            cluster,
            db,
            streams: HashMap::new(),
            cache: HashMap::new(),
        })
    }
    fn admin(&self, peer: &C::Peer) -> Result<String> {
        let id = self.cluster.administrator(peer)?;
        ensure!(!id.trim().is_empty(), "missing administrator");
        Ok(id)
    }
    fn accepted(&self, owner: &Ownership) -> Result<()> {
        ensure!(
            !owner.tenant.trim().is_empty() && !owner.human.trim().is_empty(),
            "missing owner"
        );
        self.cluster.accepted(owner)
    }
    pub(crate) fn consume(&mut self, nonce: &str, expires: i64, now: i64) -> Result<()> {
        ensure!(now < expires, "expired action");
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM used_approvals WHERE expires<?1", [now])?;
        tx.execute(
            "INSERT INTO used_approvals VALUES(?1,?2)",
            params![nonce, expires],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// The audit event and its timestamp commit atomically with revocation.
    /// A restart must never let confirmation bypass a previously issued lease.
    pub(crate) fn drained(&self, grant: &Grant, now: i64, lease: i64) -> Result<()> {
        ensure!(
            lease > 0 && self.lookup(&grant.pod)?.as_ref() == Some(grant),
            "unknown handoff"
        );
        let recorded:i64=self.db.query_row(
            "SELECT recorded FROM history WHERE json_extract(body,'$.grant.pod.clusterUid')=?1 AND json_extract(body,'$.grant.pod.uid')=?2 ORDER BY seq DESC LIMIT 1",
            params![grant.pod.cluster_uid,grant.pod.uid],|r|r.get(0))?;
        ensure!(
            recorded > 0 && now > recorded.saturating_add(lease),
            "prior authorization still draining"
        );
        Ok(())
    }
    pub(crate) fn adapter(&self) -> &C {
        &self.cluster
    }
    pub fn preauthorize(&mut self, peer: &C::Peer, scope: &Scope) -> Result<()> {
        let admin = self.admin(peer)?;
        self.accepted(&scope.owner)?;
        self.cluster.approved(scope)?;
        ensure!(
            !scope.attempt.is_empty() && !scope.uid.is_empty(),
            "invalid assignment"
        );
        self.db.execute(
            "INSERT INTO scopes VALUES(?1,?2,?3,?4)",
            params![
                serde_json::to_string(scope)?,
                admin,
                scope.cluster_uid,
                scope.uid
            ],
        )?;
        Ok(())
    }
    fn assignment(&self, scope: &Scope) -> Result<String> {
        let admin = self.db.query_row(
            "SELECT admin FROM scopes WHERE body=?1",
            [serde_json::to_string(scope)?],
            |r| r.get(0),
        )?;
        self.cluster.approved(scope)?;
        Ok(admin)
    }
    fn lookup(&self, pod: &Pod) -> Result<Option<Grant>> {
        let body: Option<String> = self
            .db
            .query_row("SELECT body FROM grants WHERE id=?1", [pod.key()?], |r| {
                r.get(0)
            })
            .optional()?;
        let grant: Option<Grant> = body.map(|s| serde_json::from_str(&s)).transpose()?;
        ensure!(
            grant.as_ref().is_none_or(|g| g.pod == *pod),
            "Pod identity changed"
        );
        Ok(grant)
    }
    fn live(&self, pod: &Pod, revision: u64) -> Result<(Grant, Observation)> {
        let grant = self.lookup(pod)?.context("Pod unavailable")?;
        ensure!(
            grant.access != Access::None && grant.revision == revision,
            "Pod unavailable"
        );
        self.accepted(&grant.owner)?;
        if let Some(s) = &grant.scope {
            self.cluster.approved(s)?;
        }
        let obs = self.cluster.observe(pod)?;
        obs.verify(pod, grant.access, grant.scope.as_ref())?;
        Ok((grant, obs))
    }
    fn record(&mut self, audit: Audit) -> Result<Grant> {
        let key = audit.grant.pod.key()?;
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO grants VALUES(?1,?2)",
            params![key, serde_json::to_string(&audit.grant)?],
        )?;
        tx.execute(
            "INSERT INTO history(body) VALUES(?1)",
            [serde_json::to_string(&audit)?],
        )?;
        tx.execute(
            "UPDATE edits SET state='fenced' WHERE pod=?1 AND state='queued'",
            [&key],
        )?;
        if !audit.include_replicas
            && let Some(scope) = &audit.grant.scope
        {
            tx.execute(
                "DELETE FROM scopes WHERE body=?1",
                [serde_json::to_string(scope)?],
            )?;
        }
        tx.commit()?;
        self.invalidate(&key);
        Ok(audit.grant)
    }
    fn invalidate(&mut self, key: &str) {
        self.cache.remove(key);
        if let Some(sender) = self.streams.remove(key) {
            sender.send_replace(true);
        }
    }
    /// Only a live controller chain can exercise a preauthorization. Any prior
    /// decision, including a tombstone, wins even after a process restart.
    pub fn enroll(&mut self, pod: Pod, scope: &Scope) -> Result<Grant> {
        let administrator = self.assignment(scope)?;
        self.accepted(&scope.owner)?;
        if let Some(old) = self.lookup(&pod)? {
            ensure!(
                old.scope.as_ref() == Some(scope) && old.access == Access::FullControl,
                "explicit handoff"
            );
            return Ok(self.live(&pod, old.revision)?.0);
        }
        self.cluster
            .observe(&pod)?
            .verify(&pod, Access::FullControl, Some(scope))?;
        let grant = Grant {
            pod,
            owner: scope.owner.clone(),
            scope: Some(scope.clone()),
            revision: 1,
            access: Access::FullControl,
        };
        self.record(Audit {
            grant,
            administrator,
            previous: Access::None,
            reason: "approved controller assignment".into(),
            include_replicas: true,
        })
    }
    /// Reopening the verifier must never replace a withdrawn authorization.
    /// Remember the original controller decision even if a handoff later
    /// removes the scope that previously permitted new replicas.
    pub(crate) fn automatic(&mut self, peer: &C::Peer, pod: Pod, scope: &Scope) -> Result<Grant> {
        self.admin(peer)?;
        let prior: Option<String> = self
            .db
            .query_row(
                "SELECT body FROM scopes WHERE cluster_uid=?1 AND controller_uid=?2",
                params![scope.cluster_uid, scope.uid],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(prior) = prior {
            ensure!(
                serde_json::from_str::<Scope>(&prior)? == *scope,
                "different controller enrollment"
            );
        } else {
            let history=self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM history WHERE json_extract(body,'$.grant.scope.cluster_uid')=?1 AND json_extract(body,'$.grant.scope.uid')=?2)",
                params![scope.cluster_uid,scope.uid], |row|row.get::<_,bool>(0))?;
            ensure!(!history, "controller enrollment was withdrawn");
            self.preauthorize(peer, scope)?;
        }
        self.enroll(pod, scope)
    }

    pub fn history(&self, peer: &C::Peer) -> Result<Vec<Audit>> {
        self.admin(peer)?;
        let mut q = self.db.prepare("SELECT body FROM history ORDER BY seq")?;
        let rows = q.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    /// Commit a withdrawal even if the cluster is unreachable. The resulting
    /// revision is a fence, not confirmation that all indirect access is gone.
    pub fn handoff(&mut self, peer: &C::Peer, change: Change) -> Result<Grant> {
        let administrator = self.admin(peer)?;
        let Change {
            pod,
            owner,
            access,
            expected_revision,
            reason,
            include_replicas,
        } = change;
        let old = self.lookup(&pod)?;
        let previous = old.as_ref().map_or(Access::None, |g| g.access);
        ensure!(
            !reason.trim().is_empty()
                && previous != access
                && old.as_ref().map_or(0, |g| g.revision) == expected_revision
                && old.as_ref().is_none_or(|g| g.owner == owner),
            "invalid handoff"
        );
        let scope = old.and_then(|g| g.scope);
        ensure!(scope.is_some() || !include_replicas, "exact selection only");
        if access > previous {
            self.accepted(&owner)?;
            if let Some(s) = &scope {
                self.cluster.approved(s)?;
            }
            self.cluster
                .observe(&pod)?
                .verify(&pod, access, scope.as_ref())?;
        }
        let grant = Grant {
            pod,
            owner,
            scope,
            revision: expected_revision
                .checked_add(1)
                .context("grant exhausted")?,
            access,
        };
        self.record(Audit {
            grant,
            administrator,
            previous,
            reason,
            include_replicas,
        })
    }
    /// Reconcile any already-dispatched operations without retrying them.
    pub fn confirm(&mut self, peer: &C::Peer, grant: &Grant) -> Result<()> {
        self.admin(peer)?;
        ensure!(
            self.lookup(&grant.pod)?.as_ref() == Some(grant),
            "stale handoff"
        );
        let key = grant.pod.key()?;
        let ids = self
            .db
            .prepare("SELECT id FROM edits WHERE pod=?1 AND state='sent'")?
            .query_map([key], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            ensure!(
                self.cluster.settled(id, &grant.pod)?,
                "incomplete handoff: dispatched operation"
            );
            self.db
                .execute("UPDATE edits SET state='settled' WHERE id=?1", [id])?;
        }
        let obs = self.cluster.observe(&grant.pod)?;
        obs.verify(&grant.pod, grant.access, None)?;
        ensure!(
            obs.indirect.is_empty(),
            "incomplete handoff: {:?}",
            obs.indirect
        );
        Ok(())
    }
    /// The signing service calls this against current cluster observations,
    /// including at lease renewal. Bind the signed envelope to a short expiry.
    pub fn receipt(&self, a: &Assignment) -> Result<Receipt> {
        let pod = Pod {
            cluster_uid: a.placement.cluster_uid.clone(),
            namespace_uid: a.placement.namespace_uid.clone(),
            namespace: a.placement.namespace.clone(),
            name: a.pod_name.clone().context("unbound name")?,
            uid: a.pod_uid.clone().context("unbound UID")?,
        };
        Ok(self.snapshot(a, pod)?.0)
    }
    /// Initial signed evidence can be issued before the assignment has a bound
    /// Pod. Only the trusted verifier receives the unredacted effective Pod.
    pub fn snapshot(&self, a: &Assignment, pod: Pod) -> Result<(Receipt, Value)> {
        let revision = self.lookup(&pod)?.context("missing grant")?.revision;
        let (grant, obs) = self.live(&pod, revision)?;
        let scope = grant.scope.context("missing controller")?;
        ensure!(scope.kind == Controller::Job, "Job required");
        let receipt = Receipt {
            cluster_uid: pod.cluster_uid,
            namespace_uid: pod.namespace_uid,
            namespace: pod.namespace,
            name: pod.name,
            uid: pod.uid,
            controller_uid: scope.uid,
            tenant: grant.owner.tenant,
            attempt: scope.attempt,
            revision,
            access: grant.access,
            verbs: obs.verbs,
        };
        receipt.verify_job(a, &obs.pod)?;
        Ok((receipt, obs.pod))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    pub pod: Pod,
    pub owner: Ownership,
    pub access: Access,
    pub expected_revision: u64,
    pub reason: String,
    pub include_replicas: bool,
}
