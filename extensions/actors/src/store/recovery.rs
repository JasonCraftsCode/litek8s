//! Offline evidence for the synthetic inventory trial. Signing keys and
//! checkpoint custody belong outside the coordinator's rollback domain.

use super::Site;
use crate::contract::digest;
use anyhow::{Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Checkpoint {
    pub tenant: String,
    pub generation: i64,
    pub position: u64,
    pub digest: String,
    pub signature: String,
}

impl Checkpoint {
    fn message(&self) -> Result<Vec<u8>> {
        Ok(serde_jcs::to_vec(&(
            "litek8s/actors/audit/v1",
            &self.tenant,
            self.generation,
            self.position,
            &self.digest,
        ))?)
    }
}

/// Essential audit events only. Keep the recovery image (authority, request
/// keys, etc.) under separate access controls.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub checkpoint: Checkpoint,
    pub events: Vec<Value>,
}

fn check_link(tenant: &str, position: usize, previous: &str, event: &Value) -> Result<String> {
    ensure!(
        event["tenant"] == tenant && event["position"] == position && event["previous"] == previous,
        "audit chain gap at {position}"
    );
    digest(event)
}

fn read_audit(db: &Connection, tenant: &str) -> Result<(Vec<Value>, String)> {
    let mut stmt = db.prepare(
        "SELECT position,previous,digest,payload FROM audit WHERE tenant=?1 ORDER BY position",
    )?;
    let mut rows = stmt.query([tenant])?;
    let mut events = Vec::new();
    let mut head = String::new();
    while let Some(row) = rows.next()? {
        let event = serde_json::from_str(&row.get::<_, String>(3)?)?;
        let pos = events.len() + 1;
        let hash = check_link(tenant, pos, &head, &event)?;
        ensure!(
            row.get::<_, i64>(0)? == i64::try_from(pos)?
                && row.get::<_, String>(1)? == head
                && row.get::<_, String>(2)? == hash,
            "corrupt audit row at {pos}"
        );
        events.push(event);
        head = hash;
    }
    Ok((events, head))
}

impl Site<'_> {
    /// Export inside Journal::write. A valid historical checkpoint proves a
    /// prefix only. It cannot authorize a restore or grant permission to send.
    pub fn export_evidence(&self, key: &SigningKey) -> Result<Evidence> {
        let (events, digest) = read_audit(self.db, &self.a.tenant)?;
        let mut checkpoint = Checkpoint {
            tenant: self.a.tenant.clone(),
            generation: self.generation,
            position: events.len().try_into()?,
            digest,
            signature: String::new(),
        };
        checkpoint.signature = hex::encode(key.sign(&checkpoint.message()?).to_bytes());
        Ok(Evidence { checkpoint, events })
    }
}

impl Evidence {
    /// Trust the verifier's enrolled key and tenant, never a key in the export.
    pub fn verify(&self, tenant: &str, key: &VerifyingKey) -> Result<()> {
        let checkpoint = &self.checkpoint;
        ensure!(
            checkpoint.tenant == tenant
                && checkpoint.generation > 0
                && checkpoint.position == u64::try_from(self.events.len())?,
            "wrong checkpoint scope or missing audit events"
        );
        let signature = Signature::from_slice(&hex::decode(&checkpoint.signature)?)?;
        key.verify_strict(&checkpoint.message()?, &signature)?;
        let mut head = String::new();
        for (i, event) in self.events.iter().enumerate() {
            head = check_link(tenant, i + 1, &head, event)?;
        }
        ensure!(head == checkpoint.digest, "audit checkpoint mismatch");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contract::CASES, domain::Authority, policy::Engine, store::Journal};
    use serde_json::json;
    use std::path::Path;

    fn fixture() -> Result<Authority> {
        Authority::fixture(
            &serde_json::from_str::<Value>(CASES)?["fixture"],
            Engine::Cel,
        )
    }

    fn signer() -> SigningKey {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed).expect("test signing key");
        SigningKey::from_bytes(&seed)
    }

    #[test]
    fn verify_export_against_independent_key_and_exact_chain() -> Result<()> {
        let a = fixture()?;
        let mut journal = Journal::open(Path::new(":memory:"))?;
        journal.enroll(&a)?;
        let signer = signer();
        let key = signer.verifying_key();
        let export = journal.write(&a.tenant, 10, |site| {
            for n in 0..260 {
                site.event("trial", json!({"n":n}))?;
            }
            site.export_evidence(&signer)
        })?;
        let bytes = serde_json::to_vec(&export)?;
        let export: Evidence = serde_json::from_slice(&bytes)?;
        assert_eq!(export.checkpoint.position, 260);
        export.verify(&a.tenant, &key)?;
        assert!(export.verify("another", &key).is_err());
        let foreign = SigningKey::from_bytes(&[1; 32]).verifying_key();
        assert!(export.verify(&a.tenant, &foreign).is_err());
        let invalid = |f: fn(&mut Evidence)| {
            let mut bad = export.clone();
            f(&mut bad);
            assert!(bad.verify(&a.tenant, &key).is_err());
        };
        invalid(|e| e.checkpoint.generation += 1);
        invalid(|e| e.checkpoint.digest.clear());
        invalid(|e| e.events.truncate(259));
        invalid(|e| e.events.swap(1, 2));
        invalid(|e| e.events[259]["evidence"]["n"] = json!(0));
        invalid(|e| e.events[0]["tenant"] = json!("another"));

        // Corruption in storage must fail before signing, too.
        journal
            .db
            .execute("INSERT INTO audit VALUES(?1,262,'','','{}')", [&a.tenant])?;
        assert!(
            journal
                .write(&a.tenant, 11, |s| s.export_evidence(&signer))
                .is_err()
        );
        Ok(())
    }
}
