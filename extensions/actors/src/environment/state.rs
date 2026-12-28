//! Retention metadata. Only an encrypted store's opaque content digests
//! cross this interface. There is no API to save a session, home or guest.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    ProjectSnapshot,
    Conversation,
    Memory,
}

/// Re-enrollment, demotion, purpose change or model/configuration change
/// gives the caller a different partition even with identical object IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Partition {
    pub tenant: String,
    pub actor: String,
    pub represented: String,
    pub owner_revision: u64,
    pub authority_revision: u64,
    pub purpose: String,
    pub harness: String,
    pub model_revision: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Retained {
    pub class: Class,
    pub partition: Partition,
    pub provenance: String,
    pub sealed_digest: String,
    pub readers: BTreeSet<String>,
    pub destinations: BTreeSet<String>,
    pub delete_at: i64,
}

pub struct Access<'a> {
    pub partition: &'a Partition,
    pub subject: &'a str,
    pub now: i64,
    pub read: bool,
    pub write: bool,
    pub share: bool,
    pub delete: bool,
    pub retain: Option<Class>,
    pub destinations: &'a BTreeSet<String>,
}

// Tombstones keep a concurrent writer from resurrecting deleted content by
// replaying an old base revision. The store deletes the ciphertext separately.
#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    entries: BTreeMap<String, (u64, Option<Retained>)>,
}

impl Index {
    fn address(access: &Access<'_>, id: &str) -> Result<String> {
        ensure!(
            !id.is_empty() && !access.subject.is_empty() && !access.partition.tenant.is_empty(),
            "missing_authority"
        );
        super::digest(&(access.partition, id))
    }

    pub fn restore(
        &self,
        access: &Access<'_>,
        id: &str,
        revision: u64,
        destination: &str,
    ) -> Result<&Retained> {
        let Some((current, Some(item))) = self.entries.get(&Self::address(access, id)?) else {
            anyhow::bail!("state_unavailable")
        };
        ensure!(
            access.read
                && access.retain == Some(item.class)
                && access.partition == &item.partition
                && item.readers.contains(access.subject)
                && *current == revision
                && access.now < item.delete_at
                && item.destinations.contains(destination)
                && access.destinations.contains(destination),
            "state_unavailable"
        );
        Ok(item)
    }

    pub fn replace(
        &mut self,
        access: &Access<'_>,
        id: &str,
        base: u64,
        item: Retained,
    ) -> Result<u64> {
        let address = Self::address(access, id)?;
        ensure!(
            access.write
                && access.retain == Some(item.class)
                && access.partition == &item.partition
                && item.delete_at > access.now
                && !item.provenance.is_empty()
                && item
                    .sealed_digest
                    .strip_prefix("sha256:")
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && item.destinations.is_subset(access.destinations)
                && item.readers.contains(access.subject)
                && (item.readers.len() == 1 || access.share),
            "retention_denied"
        );
        if let Some((current, previous)) = self.entries.get(&address) {
            ensure!(base == *current, "stale_base");
            if let Some(old) = previous {
                ensure!(
                    old.class == item.class
                        && old.readers.contains(access.subject)
                        && old.delete_at > access.now
                        && item.delete_at <= old.delete_at
                        && item.destinations.is_subset(&old.destinations),
                    "retention_denied"
                );
            }
        } else {
            ensure!(base == 0, "stale_base");
        }
        let revision = base
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision_exhausted"))?;
        self.entries.insert(address, (revision, Some(item)));
        Ok(revision)
    }

    pub fn remove(&mut self, access: &Access<'_>, id: &str, revision: u64) -> Result<String> {
        let address = Self::address(access, id)?;
        let Some((current, Some(item))) = self.entries.get(&address) else {
            anyhow::bail!("state_unavailable")
        };
        ensure!(
            access.delete
                && *current == revision
                && access.partition == &item.partition
                && access.retain == Some(item.class),
            "delete_denied"
        );
        let sealed = item.sealed_digest.clone();
        let next = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision_exhausted"))?;
        self.entries.insert(address, (next, None));
        Ok(sealed)
    }

    pub fn expire(&mut self, now: i64) -> Vec<String> {
        let mut purge = vec![];
        for (revision, entry) in self.entries.values_mut() {
            if entry.as_ref().is_some_and(|item| now >= item.delete_at) {
                purge.push(entry.take().unwrap().sealed_digest);
                *revision = revision.saturating_add(1);
            }
        }
        purge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_state_requires_fresh_consent_and_matching_scope() {
        let partition = Partition {
            tenant: "shop".into(),
            actor: "agent".into(),
            represented: "ana".into(),
            owner_revision: 1,
            authority_revision: 2,
            purpose: "review".into(),
            harness: "rig@1".into(),
            model_revision: "m1".into(),
        };
        let destinations = BTreeSet::from(["workspace".into()]);
        for class in [Class::ProjectSnapshot, Class::Conversation, Class::Memory] {
            let item = Retained {
                class,
                partition: partition.clone(),
                provenance: "read-1".into(),
                sealed_digest: crate::environment::digest(&"encrypted").unwrap(),
                readers: BTreeSet::from(["ana".into()]),
                destinations: destinations.clone(),
                delete_at: 30,
            };
            let mut access = Access {
                partition: &partition,
                subject: "ana",
                now: 1,
                read: true,
                write: true,
                share: false,
                delete: false,
                retain: None,
                destinations: &destinations,
            };
            let mut index = Index::default();
            assert!(index.replace(&access, "same", 0, item.clone()).is_err());
            access.retain = Some(class);
            assert_eq!(index.replace(&access, "same", 0, item.clone()).unwrap(), 1);
            let mut loaded: Index =
                serde_json::from_slice(&serde_json::to_vec(&index).unwrap()).unwrap();
            assert!(loaded.restore(&access, "same", 1, "workspace").is_ok());
            assert!(loaded.replace(&access, "same", 0, item.clone()).is_err());
            assert!(loaded.restore(&access, "same", 1, "public").is_err());
            assert!(loaded.remove(&access, "same", 1).is_err());
            for changed in [
                Partition {
                    tenant: "other".into(),
                    ..partition.clone()
                },
                Partition {
                    authority_revision: 3,
                    ..partition.clone()
                },
                Partition {
                    owner_revision: 2,
                    ..partition.clone()
                },
                Partition {
                    harness: "pi@1".into(),
                    ..partition.clone()
                },
            ] {
                let other = Access {
                    partition: &changed,
                    ..access
                };
                assert!(loaded.restore(&other, "same", 1, "workspace").is_err());
            }
            access.now = 30;
            assert!(loaded.restore(&access, "same", 1, "workspace").is_err());
            assert_eq!(loaded.expire(30), vec![item.sealed_digest]);
            assert!(loaded.expire(31).is_empty());
        }
    }
}
