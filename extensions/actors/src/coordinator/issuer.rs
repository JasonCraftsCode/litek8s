//! Supplemental OIDC credentials are bound to the authenticated management
//! peer. The issuer feed is supplied by the trusted site, never by a client.
//! Read it outside the journal, then serialize the revision with revocation.
//! Even a rejected login observes a newer feed before its token is checked.
use super::*;
use crate::{
    domain::directory::IssuerSnapshot,
    federation::{Action, Enrollment, Kind, Registration, Resource, Snapshot, Verified, Verifier},
};
use std::{collections::BTreeSet, io::Read};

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
        let mut members = Vec::with_capacity(doc.members.len());
        for m in doc.members {
            let kind = match m.role.as_str() {
                "requester" => Kind::Requester,
                "reviewer" => Kind::Reviewer,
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
            },
        })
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
        let config = self.cfg.issuer.as_ref().context("issuer disabled")?;
        let loaded = config.inspect(identity::now()?, &self.cfg.initial_authority()?)?;
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
        let now = identity::now()?;
        db.write(&c.tenant, i64::try_from(now)?, |s| {
            if let Some(current) = &s.a.issuer_snapshot {
                if current == &loaded.pin {
                    return Ok(());
                }
                ensure!(
                    loaded.pin.revision > current.revision
                        && loaded.pin.observed_at >= current.observed_at,
                    "obsolete issuer snapshot"
                );
            }
            ensure!(!s.locked, "issuer refresh during recovery");
            s.a.issuer_snapshot = Some(loaded.pin.clone());
            s.event("issuerSnapshot", json!(loaded.pin))
        })?;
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
        let Ok(principal) = self.principal(c, action(c, method, path, body), now) else {
            return false;
        };
        // Issuer membership is only a ceiling. A stale local group grant
        // cannot remain usable after removal in the authoritative snapshot.
        s.a.issuer_snapshot.as_ref() == Some(&self.loaded.pin)
            && s.a.shared.iter().all(|group| {
                !s.a.groups
                    .get(group)
                    .is_some_and(|members| members.contains(&c.subject))
                    || principal.groups.contains(group)
            })
    }
}
