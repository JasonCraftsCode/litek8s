//! Local actor enrollment. The TLS verifier checks the actor CA chain and the
//! peer's proof of possession. This directory pins the exact leaf to a
//! canonical person or service, independently of its X.509 display name.
//! Rotating an owner credential requires a new invitation and acceptance.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const ASSURANCE_SECONDS: u64 = 300;
const INVITATION_SECONDS: u64 = 600;

#[derive(Clone, Debug)]
pub struct Caller {
    pub tenant: String,
    pub subject: String,
    pub role: String,
    pub fresh: bool,
}

/// Operator-controlled mapping. `verifiedAt` records the Unix time of an
/// independent human assurance check, never a certificate creation time or a
/// value supplied by a client. Ordinary TLS authentication cannot refresh it.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Identity {
    pub(crate) sha256: String,
    pub(crate) tenant: String,
    pub(crate) subject: String,
    pub(crate) role: String,
    verified_at: Option<u64>,
}

impl Identity {
    pub(crate) fn is_gateway_proxy(&self) -> bool {
        self.role == "gateway" && self.subject == "service/agentgateway"
    }
}

pub(crate) struct Directory {
    identities: HashMap<[u8; 32], Identity>,
    enrollment: Option<Mutex<Connection>>,
    // A single coordinator writes enrollment. Only pins still present in
    // the operator's configuration count when rebuilding this index.
    active: RwLock<HashMap<String, HashSet<String>>>,
}

pub(crate) fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.trim() == name && !name.contains(char::is_control)
}

impl Directory {
    pub fn open(identities: Vec<Identity>, path: Option<&Path>) -> Result<Self> {
        ensure!(!identities.is_empty(), "no actor credentials enrolled");
        let mut pins = HashMap::new();
        let mut kinds = HashMap::new();
        let mut owners = HashSet::new();
        for entry in identities {
            ensure!(
                valid_name(&entry.tenant) && valid_name(&entry.subject),
                "invalid actor name"
            );
            let kind = match entry.role.as_str() {
                "owner" | "requester" | "reviewer" | "human" => "person",
                "externalAgent" | "externalCaller"
                    if entry
                        .subject
                        .strip_prefix("external/")
                        .is_some_and(crate::api::valid_id) =>
                {
                    &entry.role
                }
                "supervisor" if entry.subject.starts_with("user/") => "person",
                "supervisor"
                    if matches!(entry.subject.as_str(), "service/watch" | "agent/watch") =>
                {
                    "supervisor"
                }
                "auditor" if entry.subject == "service/auditor" => "auditor",
                "verifier" if entry.subject == "service/verifier" => "verifier",
                "operator" | "recovery" | "runner" | "connector" | "gateway" | "service" => {
                    &entry.role
                }
                _ => anyhow::bail!("unknown actor role"),
            };
            ensure!(
                entry.verified_at.is_none() || matches!(kind, "person" | "operator"),
                "service credentials cannot attest human assurance"
            );
            // Several logins may identify the same person. Do not allow a
            // service, installer or recovery credential to alias a person.
            let previous = kinds.insert(
                (entry.tenant.clone(), entry.subject.clone()),
                kind.to_owned(),
            );
            ensure!(
                previous.is_none_or(|old| old == kind),
                "conflicting actor identity kinds"
            );
            if entry.role == "owner" {
                ensure!(
                    owners.insert((entry.tenant.clone(), entry.subject.clone())),
                    "ambiguous owner invitation target"
                );
            }
            let mut pin = [0; 32];
            hex::decode_to_slice(&entry.sha256, &mut pin).context("invalid certificate SHA-256")?;
            ensure!(
                pins.insert(pin, entry).is_none(),
                "ambiguous certificate mapping"
            );
        }
        let mut active: HashMap<String, HashSet<String>> = HashMap::new();
        let Some(path) = path else {
            return Ok(Self {
                identities: pins,
                enrollment: None,
                active: RwLock::new(active),
            });
        };
        let db = Connection::open(path).context("open actor enrollment database")?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS owner_enrollment (
                 tenant TEXT NOT NULL, subject TEXT NOT NULL, leaf BLOB NOT NULL,
                 invited_by TEXT NOT NULL, issued_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
                 token_hash BLOB, accepted_at INTEGER,
                 PRIMARY KEY (tenant, subject, leaf)
             ) STRICT;",
        )?;
        for (pin, owner) in &pins {
            if owner.role == "owner"
                && db.query_row(
                    "SELECT EXISTS (SELECT 1 FROM owner_enrollment
                 WHERE tenant=?1 AND subject=?2 AND leaf=?3 AND accepted_at IS NOT NULL)",
                    params![owner.tenant, owner.subject, pin],
                    |row| row.get::<_, bool>(0),
                )?
            {
                active
                    .entry(owner.tenant.clone())
                    .or_default()
                    .insert(owner.subject.clone());
            }
        }
        Ok(Self {
            identities: pins,
            enrollment: Some(Mutex::new(db)),
            active: RwLock::new(active),
        })
    }

    pub fn roles(&self, tenant: &str) -> std::collections::BTreeSet<&str> {
        self.identities
            .values()
            .filter(|entry| entry.tenant == tenant)
            .map(|entry| entry.role.as_str())
            .collect()
    }

    pub fn resolve(&self, leaf: &[u8], now: u64) -> Option<Caller> {
        let pin: [u8; 32] = Sha256::digest(leaf).into();
        let entry = self.identities.get(&pin)?;
        let fresh = entry
            .verified_at
            .and_then(|at| now.checked_sub(at))
            .is_some_and(|age| age < ASSURANCE_SECONDS);
        if entry.role == "supervisor" && entry.subject.starts_with("user/") && !fresh {
            return None;
        }
        Some(Caller {
            tenant: entry.tenant.clone(),
            subject: entry.subject.clone(),
            role: entry.role.clone(),
            fresh,
        })
    }

    fn db(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.enrollment
            .as_ref()
            .context("enrollment disabled")?
            .lock()
            .map_err(|_| anyhow!("enrollment unavailable"))
    }

    /// The installer can only invite a separately provisioned human owner.
    /// Reissuing an unaccepted invitation invalidates the previous secret.
    pub fn invite(
        &self,
        operator: &Caller,
        subject: &str,
        now: u64,
    ) -> Result<Option<(String, u64)>> {
        if operator.role != "operator" || operator.subject == subject {
            return Ok(None);
        }
        let Some((pin, _)) = self.identities.iter().find(|(_, identity)| {
            identity.role == "owner"
                && identity.tenant == operator.tenant
                && identity.subject == subject
        }) else {
            return Ok(None);
        };
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|_| anyhow!("invitation entropy unavailable"))?;
        let token = hex::encode(secret);
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let expires_at = now
            .checked_add(INVITATION_SECONDS)
            .context("invalid invitation time")?;
        let changed = self.db()?.execute(
            "INSERT INTO owner_enrollment
             (tenant,subject,leaf,invited_by,issued_at,expires_at,token_hash)
             VALUES (?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(tenant,subject,leaf) DO UPDATE SET
               invited_by=excluded.invited_by, issued_at=excluded.issued_at,
               expires_at=excluded.expires_at, token_hash=excluded.token_hash
             WHERE accepted_at IS NULL",
            params![
                operator.tenant,
                subject,
                pin,
                operator.subject,
                i64::try_from(now)?,
                i64::try_from(expires_at)?,
                hash
            ],
        )?;
        Ok((changed == 1).then_some((token, expires_at)))
    }

    /// Consume in one statement so concurrent requests and process restarts
    /// cannot redeem the same invitation twice.
    pub fn accept(&self, owner: &Caller, leaf: &[u8], token: &str, now: u64) -> Result<bool> {
        if owner.role != "owner" || token.len() != 64 {
            return Ok(false);
        }
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let pin: [u8; 32] = Sha256::digest(leaf).into();
        let changed = self.db()?.execute(
            "UPDATE owner_enrollment SET accepted_at=?1, token_hash=NULL
             WHERE tenant=?2 AND subject=?3 AND leaf=?4 AND token_hash=?5
               AND issued_at <= ?1 AND expires_at > ?1 AND accepted_at IS NULL",
            params![i64::try_from(now)?, owner.tenant, owner.subject, pin, hash],
        )?;
        if changed == 1 {
            self.active
                .write()
                .map_err(|_| anyhow!("enrollment unavailable"))?
                .entry(owner.tenant.clone())
                .or_default()
                .insert(owner.subject.clone());
        }
        Ok(changed == 1)
    }

    pub(crate) fn enrolled_owner(&self, tenant: &str, subject: &str) -> bool {
        self.active.read().is_ok_and(|active| {
            active
                .get(tenant)
                .is_some_and(|owners| owners.contains(subject))
        })
    }

    pub fn enabled(&self, caller: &Caller) -> bool {
        self.active.read().is_ok_and(|active| {
            active
                .get(&caller.tenant)
                .is_some_and(|owners| caller.role != "owner" || owners.contains(&caller.subject))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(leaf: &[u8], role: &str, subject: &str) -> Identity {
        Identity {
            sha256: hex::encode(Sha256::digest(leaf)),
            tenant: "shop".into(),
            subject: subject.into(),
            role: role.into(),
            verified_at: None,
        }
    }

    #[test]
    fn ambiguous_mappings_and_machine_assurance_fail_at_startup() {
        let invalid = |ids| Directory::open(ids, None).is_err();
        let mut service = identity(b"bot", "service", "bot");
        service.verified_at = Some(100);
        assert!(invalid(vec![service]));
        assert!(invalid(vec![identity(
            b"key",
            "cluster-admin",
            "installer"
        )]));
        assert!(invalid(vec![
            identity(b"key", "reviewer", "lee"),
            identity(b"key", "requester", "ana"),
        ]));
        assert!(invalid(vec![
            identity(b"a", "requester", "ana"),
            identity(b"b", "runner", "ana"),
        ]));
        assert!(invalid(vec![
            identity(b"a", "owner", "mira"),
            identity(b"b", "owner", "mira"),
        ]));
    }

    #[test]
    fn login_aliases_preserve_identity_but_never_inherit_assurance() -> Result<()> {
        let mut first = identity(b"first", "requester", "ana");
        first.verified_at = Some(100);
        let alias = identity(b"alias", "reviewer", "ana");
        let directory = Directory::open(vec![first, alias], None)?;
        assert!(directory.resolve(b"foreign", 100).is_none());
        let caller = directory.resolve(b"first", 100).unwrap();
        let other = directory.resolve(b"alias", 100).unwrap();
        assert_eq!(caller.subject, other.subject);
        assert!(caller.fresh);
        assert!(!other.fresh);
        assert!(!directory.resolve(b"first", 99).unwrap().fresh);
        assert!(!directory.resolve(b"first", 400).unwrap().fresh);
        Ok(())
    }

    #[test]
    fn expired_superseded_and_replayed_invitations_are_inert() -> Result<()> {
        let db = tempfile::NamedTempFile::new()?;
        let open = || {
            Directory::open(
                vec![
                    identity(b"operator", "operator", "ops"),
                    identity(b"owner", "owner", "mira"),
                ],
                Some(db.path()),
            )
        };
        let directory = open()?;
        let operator = directory.resolve(b"operator", 100).unwrap();
        let owner = directory.resolve(b"owner", 100).unwrap();
        let (expired, end) = directory.invite(&operator, "mira", 100)?.unwrap();
        assert!(!directory.accept(&owner, b"owner", &expired, end)?);
        let (old, _) = directory.invite(&operator, "mira", end)?.unwrap();
        let (new, _) = directory.invite(&operator, "mira", end)?.unwrap();
        assert!(!directory.accept(&owner, b"owner", &old, end)?);
        assert!(!directory.accept(&owner, b"other", &new, end)?);
        assert!(!directory.accept(&owner, b"owner", &new, end - 1)?);
        assert!(directory.accept(&owner, b"owner", &new, end)?);
        drop(directory);
        let reopened = open()?;
        assert!(!reopened.accept(&owner, b"owner", &new, end)?);
        assert!(reopened.invite(&operator, "mira", end)?.is_none());
        assert!(reopened.enabled(&owner));
        let rotated = Directory::open(vec![identity(b"new", "owner", "mira")], Some(db.path()))?;
        assert!(!rotated.enabled(&owner));
        Ok(())
    }
}
