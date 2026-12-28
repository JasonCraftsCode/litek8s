//! Supplemental OIDC credentials are bound to the authenticated management
//! peer. The issuer feed is supplied by the trusted site, never by a client.
//! Read it outside the journal, then serialize the revision with revocation.
//! Even a rejected login observes a newer feed before its token is checked.
use super::*;
use crate::{
    domain::directory::IssuerSnapshot,
    federation::{Action, Enrollment, Kind, Registration, Resource, Snapshot, Verified, Verifier},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Config {
    pub registration: Registration,
    snapshot_file: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    issuer: String,
    tenant: String,
    revision: u64,
    observed_at: u64,
    jwks: Value,
    members: Vec<Member>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Member {
    subject: String,
    actor: String,
    role: String,
    groups: BTreeSet<String>,
    valid_since: u64,
}
pub(super) struct Loaded {
    verifier: Verifier,
    pin: IssuerSnapshot,
}
pub(crate) struct Proof {
    loaded: Loaded,
    verified: Verified,
    resource: Resource,
}

impl Config {
    pub(super) fn validate(&mut self, tenant: &str, base: &Path) -> Result<()> {
        let r = &self.registration;
        ensure!(
            r.tenant == tenant
                && r.exchange_client.is_none()
                && r.max_key_age <= 300
                && r.max_fact_age <= 300
                && !self.snapshot_file.as_os_str().is_empty(),
            "unsupported issuer binding"
        );
        Verifier::new(r.clone())?;
        self.snapshot_file = base.join(&self.snapshot_file);
        Ok(())
    }
    pub(super) fn report(&self) -> Value {
        let r = &self.registration;
        json!({"issuer":r.issuer,"apiAudience":r.api_audience,"mcpAudience":r.mcp_audience,
            "roles":["requester","reviewer"],"maxKeyAge":r.max_key_age,"maxFactAge":r.max_fact_age,
            "exchange":false,"source":"operator-snapshot"})
    }
    pub(super) fn inspect(&self, now: u64, authority: &Authority) -> Result<Loaded> {
        let mut bytes = Vec::new();
        std::fs::File::open(&self.snapshot_file)?
            .take(524289)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 524288, "issuer snapshot too large");
        let raw = api::parse_object(&bytes)?;
        let hash = digest(&raw)?;
        let doc: Document = serde_json::from_value(raw)?;
        ensure!(
            doc.members.len() <= 1024 && (1..=9_007_199_254_740_991).contains(&doc.revision),
            "invalid issuer snapshot"
        );
        // Reordering a full snapshot must not retire active work.
        let identities = doc
            .members
            .iter()
            .map(|m| (&m.subject, (&m.actor, &m.role, &m.groups, m.valid_since)))
            .collect::<BTreeMap<_, _>>();
        let membership_digest = digest(&identities)?;
        let mut members = Vec::with_capacity(doc.members.len());
        let mut requesters = BTreeMap::new();
        let mut reviewers = BTreeSet::new();
        for m in doc.members {
            let kind = match m.role.as_str() {
                "requester" => {
                    ensure!(
                        requesters
                            .insert(m.actor.clone(), m.groups.clone())
                            .is_none_or(|groups| groups == m.groups),
                        "inconsistent memberships for one person"
                    );
                    Kind::Requester
                }
                "reviewer" => {
                    reviewers.insert(m.actor.clone());
                    Kind::Reviewer
                }
                _ => anyhow::bail!("unsupported issuer role"),
            };
            ensure!(
                authority.directory_role(&m.actor, &m.role)
                    && m.groups
                        .iter()
                        .all(|group| authority.groups.contains_key(group)),
                "issuer entry outside the pinned local directory"
            );
            members.push(Enrollment {
                subject: m.subject,
                actor: m.actor,
                kind,
                groups: m.groups,
                valid_since: m.valid_since,
            });
        }
        let mut verifier = Verifier::new(self.registration.clone())?;
        verifier.replace_keys(
            &doc.issuer,
            doc.revision,
            doc.observed_at,
            &serde_json::to_vec(&doc.jwks)?,
            now,
        )?;
        verifier.resync(
            Snapshot {
                tenant: doc.tenant,
                issuer: doc.issuer,
                revision: doc.revision,
                observed_at: doc.observed_at,
                members,
            },
            now,
        )?;
        Ok(Loaded {
            verifier,
            pin: IssuerSnapshot {
                revision: doc.revision,
                observed_at: doc.observed_at,
                digest: hash,
                membership_digest,
                requesters,
                reviewers,
            },
        })
    }
}

impl Loaded {
    pub(super) fn publish(&self, s: &mut Site<'_>) -> Result<bool> {
        if s.locked {
            return Ok(false);
        }
        let pin = &self.pin;
        let mut changed = false;
        if let Some(current) = &s.a.issuer_snapshot {
            if pin == current {
                return Ok(true);
            }
            if pin.revision <= current.revision || pin.observed_at < current.observed_at {
                return Ok(false);
            }
            changed = pin.membership_digest != current.membership_digest;
        }
        s.a.issuer_snapshot = Some(pin.clone());
        let stopped = if changed {
            governance::invalidate(s)?.len()
        } else {
            0
        };
        s.event(
            "issuerSnapshot",
            json!({"revision":pin.revision,"digest":pin.digest,
            "observedAt":pin.observed_at,"membershipChanged":changed,"stopping":stopped}),
        )?;
        Ok(true)
    }
}

fn action(c: &Caller, method: &str, path: &str, value: &Value) -> Action {
    if method == "GET" || path == "actors/support/changes" && value["change"] == "inspectGovernance"
    {
        Action::Read
    } else if c.role == "reviewer" {
        Action::Review
    } else {
        Action::Propose
    }
}
fn purpose(c: &Caller, method: &str, path: &str, value: &Value) -> (Resource, Action) {
    if path != "/mcp" {
        return (
            Resource::Api,
            action(
                c,
                method,
                path.strip_prefix("/v1alpha1/").unwrap_or(path),
                value,
            ),
        );
    }
    // Re-evaluate against the effective API action again in the transaction.
    let mutation = value["method"] == "tools/call"
        && matches!(
            value["params"]["name"].as_str(),
            Some("operation_propose" | "access_preview")
        );
    (
        Resource::Mcp,
        if mutation {
            Action::Propose
        } else {
            Action::Read
        },
    )
}

impl Coordinator {
    pub(super) fn load_issuer(&self) -> Result<Loaded> {
        self.cfg
            .issuer
            .as_ref()
            .context("issuer disabled")?
            .inspect(identity::now()?, &self.cfg.initial_authority()?)
    }
    pub(crate) fn needs_issuer(&self, c: &Caller) -> bool {
        self.cfg.issuer.is_some() && matches!(c.role.as_str(), "requester" | "reviewer")
    }
    pub(crate) fn prove(
        &self,
        c: &Caller,
        method: &str,
        path: &str,
        body: &Value,
        token: &str,
    ) -> Result<Proof> {
        ensure!(
            c.tenant == self.cfg.tenant && self.needs_issuer(c),
            "unregistered login"
        );
        let (resource, action) = purpose(c, method, path, body);
        let loaded = self.load_issuer()?;
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
        let now = identity::now()?;
        ensure!(
            db.write(&c.tenant, i64::try_from(now)?, |s| loaded.publish(s))?,
            "obsolete issuer snapshot"
        );
        drop(db);
        let verified = loaded.verifier.verify(token, resource, action, None, now)?;
        let proof = Proof {
            loaded,
            verified,
            resource,
        };
        proof.principal(c, action, now)?;
        Ok(proof)
    }
}

impl Proof {
    fn principal(
        &self,
        c: &Caller,
        action: Action,
        now: u64,
    ) -> Result<crate::federation::Principal> {
        let p = self
            .loaded
            .verifier
            .recheck(&self.verified, self.resource, action, None, now)?;
        ensure!(
            p.caller.tenant == c.tenant
                && p.caller.subject == c.subject
                && p.represented == c.subject
                && p.caller.role == c.role,
            "credential mismatch"
        );
        Ok(p)
    }
    pub(super) fn current(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        path: &str,
        body: &Value,
    ) -> bool {
        let Ok(now) = identity::now() else {
            return false;
        };
        s.a.issuer_snapshot.as_ref() == Some(&self.loaded.pin)
            && self
                .principal(c, action(c, method, path, body), now)
                .is_ok()
    }
}
