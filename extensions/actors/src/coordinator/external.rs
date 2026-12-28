//! Private availability checks by externally operated clients. A certificate
//! identifies a client, an operator and an owner authorize its single route,
//! and an independent verifier can attest a particular laptop process.
//! Nothing in this module can create an operation, lease or workload identity.
use super::*;
use crate::domain::directory::ExternalGrant;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Serialize;
use std::collections::BTreeMap;

const ACTION: &str = "support.availability@1";
const AUDIENCE: &str = "POST /v1alpha1/external/preview";
const DOMAIN: &str = "litek8s-actors/external-laptop/v1";
const MAX_CLIENTS: usize = 64;
const MAX_GRANT: i64 = 3600;
const MAX_OBSERVATION: i64 = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    #[serde(deserialize_with = "succession::verification_key")]
    verifier_key: Option<VerifyingKey>,
    #[serde(skip)]
    pins: BTreeMap<String, Pin>,
}

struct Pin {
    role: String,
    leaf: String,
}

impl Settings {
    pub(super) fn validate_external(&mut self, transport: &api::Management) -> Result<()> {
        let entries = transport.identities();
        let client = |role: &str| matches!(role, "externalAgent" | "externalCaller");
        let count = entries.iter().filter(|i| client(&i.role)).count();
        let Some(config) = &mut self.external else {
            ensure!(count == 0, "external clients require explicit enrollment");
            return Ok(());
        };
        let key = config.verifier_key.context("external verifier required")?;
        ensure!(
            self.profile == "management"
                && self.directory.is_some()
                && self.issuer.is_none()
                && self.governance.is_none()
                && self.active_policy.is_none()
                && self.database != Path::new("@postgres")
                && (1..=MAX_CLIENTS).contains(&count)
                && ![self.departure_key, self.retirement_key, self.audit_key].contains(&Some(key)),
            "external clients require a local management directory and a dedicated verifier"
        );
        for entry in entries
            .iter()
            .filter(|i| client(&i.role) || i.role == "owner")
        {
            let pin = Pin {
                role: entry.role.clone(),
                leaf: entry.sha256.to_ascii_lowercase(),
            };
            ensure!(
                config.pins.insert(entry.subject.clone(), pin).is_none(),
                "external registration requires one leaf per identity"
            );
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Enroll {
    client_id: String,
    expires_at: i64,
    binary_sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    client_id: String,
    grant_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttestedPreview {
    action: String,
    observation: Observation,
    signature: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    audience: String,
    action: String,
    tenant: String,
    grant_id: String,
    client_id: String,
    leaf_sha256: String,
    owner: String,
    environment: String,
    binary_sha256: String,
    process_id: u32,
    sequence: u64,
    issued_at: i64,
    expires_at: i64,
}

fn boundary() -> Value {
    json!({"enforcement":"actorApi","managedWorkload":false,"execution":false,
        "remoteState":"unknown","remoteTermination":"unconfirmed","remoteCleanup":"unknown",
        "localFilesControlled":false,"internetControlled":false,"externalSpendingControlled":false})
}

fn current_owner(s: &Site<'_>, directory: &identity::Directory, who: &str) -> bool {
    s.a.owners.get(SUPPORT).is_some_and(|id| id == who)
        && s.a.person(who) == who
        && s.a.human(who)
        && s.a.directory_role(who, "owner")
        && directory.enrolled_owner(&s.a.tenant, who)
}

fn site_available(s: &Site<'_>) -> bool {
    !s.locked
        && !s.a.suspended
        && s.now < s.a.expires
        && s.a.revision >= s.a.minimum
        && s.a.accepted(SUPPORT)
        && !s.a.personal
        && s.a.mapping().is_none()
}

fn record(s: &Site<'_>, grant: &ExternalGrant, status: &str, by: &str) -> Result<Value> {
    let view = json!({"clientId":grant.client_id,"grantId":grant.grant_id,"role":grant.role,
        "owner":grant.owner,"action":ACTION,"issuedAt":grant.issued_at,"expiresAt":grant.expires_at,
        "binarySha256":grant.binary_sha256,"status":status,"boundary":boundary()});
    s.event(
        "externalGrant",
        json!({"by":by,"grant":view,"bindingDigest":grant.binding}),
    )?;
    Ok(view)
}

/// Replacing a credential or verifier, or removing the profile, must never
/// let an old grant spring back to life when a previous file is restored.
pub(super) fn reconcile(s: &mut Site<'_>, config: Option<&Config>) -> Result<()> {
    if s.locked {
        return Ok(());
    }
    let mut stale = Vec::new();
    for grant in
        s.a.external_grants
            .values()
            .filter(|g| g.revoked_at.is_none())
    {
        let binding = config.map(|v| v.binding(s, grant)).transpose()?.flatten();
        if binding.as_ref() != Some(&grant.binding) {
            stale.push(grant.clone());
        }
    }
    for mut grant in stale {
        grant.revoked_at = Some(s.now);
        record(s, &grant, "revoked", "registrationChanged")?;
        s.a.external_grants.insert(grant.client_id.clone(), grant);
    }
    Ok(())
}

impl Config {
    pub(super) fn report(&self) -> Value {
        json!({"action":ACTION,"maxGrantSeconds":MAX_GRANT,"maxObservationSeconds":MAX_OBSERVATION,
            "ownerAcceptance":true,"boundary":boundary()})
    }
    fn binding(&self, s: &Site<'_>, g: &ExternalGrant) -> Result<Option<String>> {
        let (Some(pin), Some(owner), Some(key)) = (
            self.pins.get(&g.client_id),
            self.pins.get(&g.owner),
            self.verifier_key,
        ) else {
            return Ok(None);
        };
        if pin.role != g.role || owner.role != "owner" {
            return Ok(None);
        }
        Ok(Some(digest(&(
            DOMAIN,
            ACTION,
            &s.a.tenant,
            s.generation,
            s.a.revision,
            s.a.basis("external"),
            &g.client_id,
            &g.role,
            &pin.leaf,
            &g.owner,
            &owner.leaf,
            hex::encode(key.as_bytes()),
            &g.binary_sha256,
        ))?))
    }
    fn status(
        &self,
        s: &Site<'_>,
        directory: &identity::Directory,
        g: &ExternalGrant,
    ) -> Result<&'static str> {
        Ok(if g.revoked_at.is_some() {
            "revoked"
        } else if s.now >= g.expires_at {
            "expired"
        } else if !site_available(s)
            || s.now < g.issued_at
            || !current_owner(s, directory, &g.owner)
            || self.binding(s, g)?.as_ref() != Some(&g.binding)
            || g.accepted_at.is_some_and(|at| at > s.now)
            || g.observed_at.is_some_and(|at| at > s.now)
        {
            "inactive"
        } else if g.accepted_at.is_none() {
            "pending"
        } else {
            "active"
        })
    }
    pub(super) fn handle(
        &self,
        s: &mut Site<'_>,
        directory: &identity::Directory,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: Value,
    ) -> Result<Reply> {
        // SQLite's writer lock can outlive a short-lived proof.
        s.now = i64::try_from(identity::now()?)?;
        let operator = c.role == "operator";
        match (method, parts) {
            ("GET", ["external"]) if operator => {
                let mut items = vec![];
                for grant in s.a.external_grants.values() {
                    items.push(json!({"clientId":grant.client_id,"grantId":grant.grant_id,"role":grant.role,
                        "owner":grant.owner,"expiresAt":grant.expires_at,"status":self.status(s,directory,grant)?,
                        "lastSequence":grant.last_sequence,"lastObservedAt":grant.observed_at}));
                }
                Ok((200, json!({"items":items,"boundary":boundary()})))
            }
            _ if s.locked => Ok(denied()),
            ("POST", ["external", "enroll"]) if operator && site_available(s) => {
                let req: Enroll = parse(body)?;
                let Some(pin) = self.pins.get(&req.client_id) else {
                    return Ok(denied());
                };
                let valid_binary = match pin.role.as_str() {
                    "externalAgent" => req.binary_sha256.as_ref().is_some_and(|v| {
                        v.len() == 64
                            && v.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    }),
                    "externalCaller" => req.binary_sha256.is_none(),
                    _ => false,
                };
                let Some(owner) = s.a.owners.get(SUPPORT) else {
                    return Ok(denied());
                };
                if !current_owner(s, directory, owner)
                    || !valid_binary
                    || req.expires_at <= s.now
                    || req.expires_at > s.now + MAX_GRANT
                    || req.expires_at > s.a.expires
                {
                    return Ok(denied());
                }
                if let Some(old) = s.a.external_grants.get(&req.client_id)
                    && !matches!(self.status(s, directory, old)?, "revoked" | "expired")
                {
                    return Ok(conflict());
                }
                // The audit retains the full history of expired/revoked entries.
                s.a.external_grants
                    .retain(|id, grant| self.pins.contains_key(id) || grant.revoked_at.is_none());
                if s.a.external_grants.len() >= MAX_CLIENTS
                    && !s.a.external_grants.contains_key(&req.client_id)
                {
                    return Ok(denied());
                }
                let mut grant = ExternalGrant {
                    grant_id: id()?,
                    client_id: req.client_id,
                    role: pin.role.clone(),
                    owner: owner.clone(),
                    binary_sha256: req.binary_sha256,
                    binding: String::new(),
                    issued_at: s.now,
                    expires_at: req.expires_at,
                    accepted_at: None,
                    revoked_at: None,
                    last_sequence: 0,
                    observed_at: None,
                };
                grant.binding = self
                    .binding(s, &grant)?
                    .context("missing external binding")?;
                let view = record(s, &grant, "pending", &c.subject)?;
                s.a.external_grants.insert(grant.client_id.clone(), grant);
                Ok((202, view))
            }
            ("POST", ["external", step @ ("accept" | "revoke")]) => {
                let req: Change = parse(body)?;
                let Some(mut grant) =
                    s.a.external_grants
                        .get(&req.client_id)
                        .filter(|g| g.grant_id == req.grant_id)
                        .cloned()
                else {
                    return Ok(denied());
                };
                let owner = c.role == "owner"
                    && c.subject == grant.owner
                    && current_owner(s, directory, &c.subject);
                let status = match *step {
                    "accept"
                        if owner && c.fresh && self.status(s, directory, &grant)? == "pending" =>
                    {
                        grant.accepted_at = Some(s.now);
                        "active"
                    }
                    "revoke" if operator || owner => {
                        grant.revoked_at.get_or_insert(s.now);
                        "revoked"
                    }
                    _ => return Ok(denied()),
                };
                let view = record(s, &grant, status, &c.subject)?;
                s.a.external_grants.insert(grant.client_id.clone(), grant);
                Ok((200, view))
            }
            ("POST", ["external", "preview"]) => self.preview(s, directory, c, body),
            _ => Ok(denied()),
        }
    }
    fn preview(
        &self,
        s: &mut Site<'_>,
        directory: &identity::Directory,
        c: &Caller,
        body: Value,
    ) -> Result<Reply> {
        let Some(mut g) = s.a.external_grants.get(&c.subject).cloned() else {
            return Ok(denied());
        };
        if c.role != g.role
            || c.subject != g.client_id
            || self.status(s, directory, &g)? != "active"
        {
            return Ok(denied());
        }
        let proof = match c.role.as_str() {
            "externalAgent" => {
                let Ok(req) = serde_json::from_value::<AttestedPreview>(body) else {
                    return Ok(denied());
                };
                if !self.verify(s, &g, &req)? {
                    return Ok(denied());
                }
                g.last_sequence = req.observation.sequence;
                g.observed_at = Some(req.observation.issued_at);
                s.a.external_grants.insert(c.subject.clone(), g.clone());
                json!({"observationDigest":digest(&req.observation)?,"sequence":g.last_sequence,"observedAt":g.observed_at})
            }
            "externalCaller"
                if serde_json::from_value::<Preview>(body).is_ok_and(|v| v.action == ACTION) =>
            {
                Value::Null
            }
            _ => return Ok(denied()),
        };
        let view = json!({"action":ACTION,"actor":SUPPORT,"available":true,"role":c.role,"boundary":boundary()});
        s.event(
            "externalPreview",
            json!({"clientId":c.subject,"grantId":g.grant_id,"owner":g.owner,
            "proof":proof,"preview":view}),
        )?;
        Ok((200, view))
    }
    fn verify(&self, s: &Site<'_>, g: &ExternalGrant, req: &AttestedPreview) -> Result<bool> {
        let o = &req.observation;
        let Some(pin) = self.pins.get(&g.client_id) else {
            return Ok(false);
        };
        if req.action != ACTION
            || o.audience != AUDIENCE
            || o.action != ACTION
            || o.tenant != s.a.tenant
            || o.grant_id != g.grant_id
            || o.client_id != g.client_id
            || o.leaf_sha256 != pin.leaf
            || o.owner != g.owner
            || o.environment != "laptop"
            || g.binary_sha256.as_ref() != Some(&o.binary_sha256)
            || o.process_id == 0
            || g.last_sequence.checked_add(1) != Some(o.sequence)
            || o.issued_at < g.accepted_at.unwrap_or(i64::MAX)
            || o.issued_at < g.observed_at.unwrap_or_default()
            || o.issued_at > s.now
            || s.now >= o.expires_at
            || o.expires_at > g.expires_at
            || o.expires_at > o.issued_at + MAX_OBSERVATION
        {
            return Ok(false);
        }
        let Ok(bytes) = hex::decode(&req.signature) else {
            return Ok(false);
        };
        let Ok(signature) = Signature::from_slice(&bytes) else {
            return Ok(false);
        };
        let signed = serde_jcs::to_vec(&(DOMAIN, o))?;
        Ok(self
            .verifier_key
            .is_some_and(|key| key.verify_strict(&signed, &signature).is_ok()))
    }
}
