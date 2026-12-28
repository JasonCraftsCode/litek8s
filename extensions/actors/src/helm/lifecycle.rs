use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    Upgrade {
        chart_digest: String,
        values_digest: String,
    },
    Rollback {
        revision: u64,
    },
    Uninstall,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    pub operation: String,
    pub target: Installation,
    pub expected_revision: u64,
    pub grant_revision: u64,
    pub action: Action,
}

/// Produced by the trusted local renderer, never by the actor. The initial
/// profile refuses every hook and unbounded create. A host must prove the
/// complete effect set including deletes and controller side effects.
#[derive(Clone, Serialize)]
pub struct Resource {
    pub kind: String,
    pub name: String,
    pub namespace_uid: Option<String>,
    pub installation_uid: String,
    pub shared: bool,
    pub hook: bool,
    pub creating: bool,
}

#[derive(Clone, Serialize)]
pub struct Impact {
    pub resources: Vec<Resource>,
    pub rendered_digest: String,
    pub exclusive_handoff: bool,
    pub complete_and_enforceable: bool,
    pub create_admission: bool,
    pub valid_until: u64,
}

pub struct Approval {
    pub id: String,
    pub digest: String,
    pub expires_at: u64,
}

/// This send right is emitted only once, after durable issue. A timeout or
/// dropped response must be reconciled by operation ID without replay.
pub struct Issue {
    pub(super) change: Change,
    pub(super) digest: String,
    pub(super) valid_until: u64,
}

impl Issue {
    /// Consume the only send right. The executor must preserve the operation
    /// key and enforce the reviewed release revision and resource fences.
    /// Failure or expiration never authorizes retry or releases the hold.
    pub fn dispatch<T>(self, now: u64, send: impl FnOnce(&Change, &str) -> Result<T>) -> Result<T> {
        ensure!(now < self.valid_until, "expired_issue");
        send(&self.change, &self.digest)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Applied { revision: u64 },
    Uninstalled,
    NoEffect,
}

pub struct Receipt {
    pub tenant: String,
    pub operation: String,
    pub digest: String,
    pub outcome: Outcome,
}

fn sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn inspect(
    db: &Connection,
    source: &impl Evidence,
    peer: &Peer,
    change: &Change,
    now: u64,
) -> Result<(Grant, String, u64)> {
    let Peer::Actor { tenant, subject } = peer else {
        anyhow::bail!("unavailable")
    };
    let grant = load(db, tenant, &change.target)?
        .filter(|g| {
            g.level == Level::FullControl
                && g.revision == change.grant_revision
                && g.expires_at > now
        })
        .context("unavailable")?;
    let until = source
        .read_until(peer, &grant, now)
        .filter(|t| *t > now)
        .context("unavailable")?;
    ensure!(
        id(subject) && id(&change.operation) && source.accepted_owner(&grant, now),
        "unavailable"
    );
    let status = observe(source, &change.target, now).context("unavailable")?;
    ensure!(
        status.revision == change.expected_revision,
        "release_revision_changed"
    );
    match &change.action {
        Action::Upgrade {
            chart_digest,
            values_digest,
        } => ensure!(
            sha256(chart_digest) && sha256(values_digest),
            "unverified_inputs"
        ),
        Action::Rollback { revision } => ensure!(
            *revision > 0 && *revision < status.revision,
            "invalid_rollback"
        ),
        Action::Uninstall => {}
    }
    let effects = source.impact(change).context("impact_unavailable")?;
    ensure!(
        effects.valid_until > now
            && effects.exclusive_handoff
            && effects.complete_and_enforceable
            && sha256(&effects.rendered_digest)
            && !effects.resources.is_empty(),
        "handoff_or_impact_unverified"
    );
    for resource in &effects.resources {
        ensure!(
            matches!(
                resource.kind.as_str(),
                "Deployment" | "StatefulSet" | "Service" | "ConfigMap"
            ) && id(&resource.name)
                && !resource.shared
                && !resource.hook
                && (!resource.creating
                    || effects.create_admission && !matches!(change.action, Action::Uninstall))
                && resource.namespace_uid.as_ref() == Some(&change.target.namespace_uid)
                && resource.installation_uid == change.target.installation_uid,
            "outside_release"
        );
    }
    // Observation freshness is checked independently. Renewing a lease
    // cannot approve changed content or a different set of resources.
    let fingerprint = digest(&(
        peer,
        &grant,
        change,
        &effects.rendered_digest,
        &effects.resources,
    ))?;
    let deadline = until
        .min(grant.expires_at)
        .min(status.valid_until)
        .min(effects.valid_until);
    Ok((grant, fingerprint, deadline))
}

impl<E: Evidence> Adapter<E> {
    pub fn preview(&self, peer: &Peer, change: &Change, now: u64) -> Result<String> {
        ensure!(
            change.target.cluster_uid == self.site.cluster_uid
                && change.target.namespace_uid != self.site.runner_namespace_uid,
            "unavailable"
        );
        Ok(inspect(&self.db, &self.evidence, peer, change, now)?.1)
    }

    pub fn issue(&mut self, peer: &Peer, change: Change, now: u64) -> Result<Issue> {
        ensure!(
            change.target.cluster_uid == self.site.cluster_uid
                && change.target.namespace_uid != self.site.runner_namespace_uid,
            "unavailable"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (grant, fingerprint, deadline) = inspect(&tx, &self.evidence, peer, &change, now)?;
        let approval = self
            .evidence
            .approval(peer, &grant, &change, &fingerprint, now)
            .context("approval_required")?;
        ensure!(
            id(&approval.id) && approval.digest == fingerprint && approval.expires_at > now,
            "stale_approval"
        );
        let valid_until = deadline.min(approval.expires_at);
        let uninstall = matches!(change.action, Action::Uninstall);
        tx.execute("INSERT INTO issues(tenant,operation,installation,digest,approval,uninstall,revision) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![grant.tenant,change.operation,digest(&grant.target)?,fingerprint,approval.id,uninstall,i64::try_from(change.expected_revision)?])
            .context("operation, approval or release already reserved")?;
        let event = serde_json::json!({"issued":change,"tenant":grant.tenant,"actor":peer,
            "digest":fingerprint,"approval":approval.id,"validUntil":valid_until});
        tx.execute(
            "INSERT INTO audit(at,event) VALUES(?1,?2)",
            params![i64::try_from(now)?, event.to_string()],
        )?;
        tx.commit()?;
        self.invalidate(&change.target);
        Ok(Issue {
            change,
            digest: fingerprint,
            valid_until,
        })
    }

    /// Authenticated, final executor evidence remains admissible after any
    /// handoff. No receipt or a failed lookup changes nothing.
    pub fn reconcile(&mut self, peer: &Peer, receipt: Receipt, now: u64) -> Result<bool> {
        ensure!(
            matches!(peer,Peer::Executor(name) if name==&self.site.executor),
            "wrong_executor"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (expected,uninstall,revision,existing):(String,bool,i64,Option<String>)=tx.query_row(
            "SELECT digest,uninstall,revision,outcome FROM issues WHERE tenant=?1 AND operation=?2",
            params![receipt.tenant,receipt.operation],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)))?;
        ensure!(expected == receipt.digest, "receipt_mismatch");
        match receipt.outcome {
            Outcome::Applied { revision: after } => {
                ensure!(
                    !uninstall && after > u64::try_from(revision)?,
                    "wrong_revision"
                )
            }
            Outcome::Uninstalled => ensure!(uninstall, "wrong_action"),
            Outcome::NoEffect => {}
        }
        let encoded = serde_json::to_string(&receipt.outcome)?;
        if let Some(old) = existing {
            ensure!(old == encoded, "conflicting_receipt");
            return Ok(false);
        }
        tx.execute(
            "UPDATE issues SET outcome=?1 WHERE tenant=?2 AND operation=?3",
            params![encoded, receipt.tenant, receipt.operation],
        )?;
        let event = serde_json::json!({"reconciled":receipt.operation,"tenant":receipt.tenant,"digest":expected,
            "executor":self.site.executor,"outcome":receipt.outcome});
        tx.execute(
            "INSERT INTO audit(at,event) VALUES(?1,?2)",
            params![i64::try_from(now)?, event.to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }
}
