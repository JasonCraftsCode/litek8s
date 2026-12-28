//! Offline OIDC access-token verifier. This module has no listener, network
//! client, issuer secrets or authority to enroll owners. An optional management
//! profile checks these proofs in addition to the pinned mTLS peer.
//!
//! Load [Registration] from operator configuration after verifying client
//! isolation at the issuer. Refresh public keys and full, authoritative
//! directory snapshots *outside* journal transactions. Call [Verifier::verify]
//! on the intended authenticated route and [Verifier::recheck] against the
//! current local delegation and facts in the issue transaction. A shared
//! issuer must prohibit combined cluster and actor audiences at issuance.
//! Never populate these inputs from an actor request or its group claims.
//!
//! Before use, qualify issuer release, key rotation, group removal, step-up
//! and separate resource issuance on the actual provider and cluster. Use a
//! dedicated authorization-code client with PKCE. Register independent
//! machine clients. Leave token exchange off until `act` is verified end to
//! end. This verifier accepts signed `at+jwt` tokens with `client_id`, `jti`
//! and operation scopes. Anonymous, brokered, sender-bound, opaque and
//! post-quantum access tokens require a different qualified profile.
//!
//! Never cache [Principal] as a grant. Keep the proof private to one request,
//! preserve the represented subject separately, and still check the local
//! grants, owner acceptance and independent review at issue. On a missing
//! invalidation event call [Verifier::invalidate]. After a restart or restore,
//! fetch complete current snapshots before admitting credentials.
use crate::identity::Caller;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod token;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Api,
    Mcp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    Propose,
    Review,
}

impl Action {
    fn scope(self, format: ScopeFormat) -> &'static str {
        match (format, self) {
            (ScopeFormat::Dot, Self::Read) => "actors.read",
            (ScopeFormat::Dot, Self::Propose) => "actors.propose",
            (ScopeFormat::Dot, Self::Review) => "actors.review",
            (ScopeFormat::Colon, Self::Read) => "actors:read",
            (ScopeFormat::Colon, Self::Propose) => "actors:propose",
            (ScopeFormat::Colon, Self::Review) => "actors:review",
        }
    }
}

/// Match the reviewed issuer registration exactly. Rauthy 0.38.5 requires
/// colon-separated actor scopes. Never infer the dialect from a token.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScopeFormat {
    #[default]
    Dot,
    Colon,
}
impl ScopeFormat {
    fn standard(&self) -> bool {
        *self == Self::Dot
    }
}

/// The gate applies only to issuers qualified for this strict bearer profile.
/// Exchange uses its own client and is disabled when its ID is absent.
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registration {
    #[serde(default)]
    pub enabled: bool,
    pub tenant: String,
    pub issuer: String,
    pub api_audience: String,
    pub mcp_audience: String,
    pub cluster_client: String,
    pub actor_client: String,
    #[serde(default, skip_serializing_if = "ScopeFormat::standard")]
    pub scope_format: ScopeFormat,
    pub exchange_client: Option<String>,
    pub assurance_context: String,
    pub max_fact_age: u64,
    pub max_key_age: u64,
    /// Reviewed actor client resource allowlist, without a default audience.
    pub allowed_resources: Vec<String>,
    #[serde(default)]
    pub default_audience: Option<String>,
    #[serde(default)]
    pub brokered: bool,
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && !id.contains(char::is_whitespace)
        && !id.contains(char::is_control)
}

impl Registration {
    fn check(&self) -> Result<()> {
        ensure!(
            self.enabled && !self.brokered && self.default_audience.is_none(),
            "unsupported_federation_profile"
        );
        let issuer = reqwest::Url::parse(&self.issuer).context("invalid_issuer")?;
        ensure!(
            valid(&self.issuer)
                && issuer.scheme() == "https"
                && issuer.has_host()
                && issuer.username().is_empty()
                && issuer.password().is_none()
                && issuer.query().is_none()
                && issuer.fragment().is_none(),
            "invalid_issuer"
        );
        let mut unique = BTreeSet::new();
        for id in [
            &self.api_audience,
            &self.mcp_audience,
            &self.cluster_client,
            &self.actor_client,
        ]
        .into_iter()
        .chain(self.exchange_client.iter())
        {
            ensure!(
                valid(id) && unique.insert(id),
                "overlapping_client_or_audience"
            );
        }
        ensure!(
            self.allowed_resources.len() == 2
                && self.allowed_resources.contains(&self.api_audience)
                && self.allowed_resources.contains(&self.mcp_audience),
            "unsafe_resource_registration"
        );
        ensure!(
            valid(&self.tenant)
                && valid(&self.assurance_context)
                && self.max_fact_age > 0
                && self.max_key_age > 0,
            "invalid_registration"
        );
        Ok(())
    }

    fn audience(&self, resource: Resource) -> &str {
        match resource {
            Resource::Api => &self.api_audience,
            Resource::Mcp => &self.mcp_audience,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Requester,
    Reviewer,
    Service { client: String },
}

/// Assigned locally to a verified issuer+subject, independent of JWT roles,
/// email, groups or Kubernetes identities. Omit a suspended login.
#[derive(Clone)]
pub struct Enrollment {
    pub subject: String,
    pub actor: String,
    pub kind: Kind,
    pub groups: BTreeSet<String>,
    pub valid_since: u64,
}

#[derive(Clone)]
pub struct Snapshot {
    pub tenant: String,
    pub issuer: String,
    pub observed_at: u64,
    pub revision: u64,
    pub members: Vec<Enrollment>,
}

/// Supplied only by the coordinator after checking the live grant chain.
/// A valid token on its own cannot supply this proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegation {
    pub id: String,
    pub revision: u64,
    pub tenant: String,
    pub represented: String,
    pub actor: String,
    pub resource: Resource,
    pub action: Action,
    pub expires_at: u64,
}

/// Ephemeral, authenticated request context. No raw bearer material is kept.
pub struct Verified {
    instance: Arc<()>,
    token: token::Subject,
    issuer: String,
    tenant: String,
    resource: Resource,
    action: Action,
    delegation: Option<Delegation>,
    revision: u64,
}

pub struct Principal {
    pub caller: Caller,
    pub represented: String,
    pub groups: BTreeSet<String>,
    pub facts_revision: u64,
    pub valid_until: u64,
}

pub struct Verifier {
    instance: Arc<()>,
    config: Registration,
    keys: token::Keys,
    members: BTreeMap<String, Enrollment>,
    revision: u64,
    observed_at: u64,
    synchronized: bool,
}

impl Verifier {
    pub fn new(config: Registration) -> Result<Self> {
        config.check()?;
        Ok(Self {
            instance: Arc::new(()),
            config,
            keys: token::Keys::default(),
            members: BTreeMap::new(),
            revision: 0,
            observed_at: 0,
            synchronized: false,
        })
    }

    /// Only supply bytes fetched under the pinned issuer's authenticated
    /// discovery configuration. No token-supplied URLs are dereferenced.
    pub fn replace_keys(
        &mut self,
        issuer: &str,
        revision: u64,
        observed_at: u64,
        jwks: &[u8],
        now: u64,
    ) -> Result<()> {
        ensure!(
            issuer == self.config.issuer && fresh(observed_at, self.config.max_key_age, now),
            "stale_or_foreign_keys"
        );
        self.keys.replace(revision, observed_at, jwks)
    }

    /// A detected gap fences use until an authoritative, newer full snapshot.
    pub fn invalidate(&mut self) {
        self.synchronized = false;
    }

    pub fn resync(&mut self, source: Snapshot, now: u64) -> Result<()> {
        ensure!(
            source.issuer == self.config.issuer
                && source.tenant == self.config.tenant
                && source.revision > self.revision
                && source.observed_at >= self.observed_at
                && fresh(source.observed_at, self.config.max_fact_age, now),
            "stale_or_foreign_facts"
        );
        self.invalidate();
        let mut members = BTreeMap::new();
        let mut actors = BTreeMap::new();
        let mut clients = BTreeSet::new();
        for member in source.members {
            ensure!(
                valid(&member.subject)
                    && valid(&member.actor)
                    && member.valid_since <= source.observed_at,
                "invalid_identity"
            );
            let service = matches!(member.kind, Kind::Service { .. });
            if let Kind::Service { client } = &member.kind {
                ensure!(
                    valid(client)
                        && client != &self.config.actor_client
                        && client != &self.config.cluster_client
                        && Some(client) != self.config.exchange_client.as_ref()
                        && clients.insert(client.clone()),
                    "ambiguous_machine_client"
                );
            }
            ensure!(
                actors
                    .insert(member.actor.clone(), service)
                    .is_none_or(|previous| previous == service),
                "machine_human_alias"
            );
            ensure!(
                members.insert(member.subject.clone(), member).is_none(),
                "duplicate_login"
            );
        }
        self.members = members;
        self.revision = source.revision;
        self.observed_at = source.observed_at;
        self.synchronized = true;
        Ok(())
    }

    pub fn verify(
        &self,
        bearer: &str,
        resource: Resource,
        action: Action,
        grant: Option<&Delegation>,
        now: u64,
    ) -> Result<Verified> {
        let token = self
            .keys
            .verify(&self.config, bearer, resource, action, now)?;
        let verified = Verified {
            instance: self.instance.clone(),
            token,
            issuer: self.config.issuer.clone(),
            tenant: self.config.tenant.clone(),
            resource,
            action,
            delegation: grant.cloned(),
            revision: self.revision,
        };
        self.recheck(&verified, resource, action, grant, now)?;
        Ok(verified)
    }

    /// Repeat under the same local serialization as any authority change.
    /// The route, scope and grant come from the server's current operation.
    pub fn recheck(
        &self,
        verified: &Verified,
        resource: Resource,
        action: Action,
        grant: Option<&Delegation>,
        now: u64,
    ) -> Result<Principal> {
        let config = &self.config;
        let token = &verified.token;
        ensure!(
            Arc::ptr_eq(&verified.instance, &self.instance)
                && verified.issuer == config.issuer
                && verified.tenant == config.tenant
                && verified.resource == resource
                && verified.action == action
                && verified.delegation.as_ref() == grant,
            "changed_request"
        );
        ensure!(
            self.synchronized
                && self.revision == verified.revision
                && fresh(self.observed_at, config.max_fact_age, now),
            "stale_facts"
        );
        let until = self
            .keys
            .expiry(config, token, now)?
            .min(self.observed_at.saturating_add(config.max_fact_age));
        let lookup = |id: &str| {
            self.members
                .get(id)
                .filter(|m| m.valid_since <= token.issued_at)
                .context("unregistered_subject")
        };
        let subject = lookup(&token.subject)?;
        let (caller, expiry) = match (&token.actor, grant) {
            (None, None) => {
                let client = match &subject.kind {
                    Kind::Service { client } => client,
                    _ => &config.actor_client,
                };
                ensure!(token.client == *client, "wrong_client");
                (subject, until)
            }
            (Some(actor), Some(grant)) => {
                let current = lookup(actor)?;
                ensure!(
                    config.exchange_client.as_ref() == Some(&token.client)
                        && matches!(current.kind, Kind::Service { .. })
                        && !matches!(subject.kind, Kind::Service { .. })
                        && valid(&grant.id)
                        && grant.revision > 0
                        && grant.tenant == config.tenant
                        && grant.resource == resource
                        && grant.action == action
                        && grant.expires_at > now
                        && grant.represented == subject.actor
                        && grant.actor == current.actor,
                    "invalid_delegation"
                );
                (current, until.min(grant.expires_at))
            }
            _ => anyhow::bail!("missing_actor_or_grant"),
        };
        let role = match caller.kind {
            Kind::Service { .. } => "service",
            Kind::Requester => "requester",
            Kind::Reviewer => "reviewer",
        };
        let step_up = token
            .assurance_until
            .filter(|at| now < *at && !matches!(caller.kind, Kind::Service { .. }));
        match action {
            Action::Review => ensure!(
                resource == Resource::Api && caller.kind == Kind::Reviewer && step_up.is_some(),
                "independent_step_up_required"
            ),
            Action::Propose => ensure!(caller.kind != Kind::Reviewer, "invocation_grant_required"),
            Action::Read => {}
        }
        Ok(Principal {
            caller: Caller {
                tenant: config.tenant.clone(),
                subject: caller.actor.clone(),
                role: role.into(),
                fresh: step_up.is_some(),
            },
            represented: subject.actor.clone(),
            groups: caller.groups.clone(),
            facts_revision: self.revision,
            valid_until: expiry.min(step_up.unwrap_or(expiry)),
        })
    }
}

fn fresh(observed: u64, age: u64, now: u64) -> bool {
    observed <= now && now < observed.saturating_add(age)
}

#[cfg(test)]
mod tests;
