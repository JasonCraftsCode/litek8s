//! Local tenant retirement. The independent custodian must have been pinned
//! when this specific tenant was first created. An operator cannot introduce
//! a signing authority at deletion time.

use super::*;
use ed25519_dalek::VerifyingKey;
use rusqlite::Transaction;

const MARKER: &str = r#"{"retirement":"#;

pub(super) fn require_active(raw: &str) -> Result<()> {
    ensure!(!raw.starts_with(MARKER), "tenant permanently retired");
    Ok(())
}

fn pin(db: &Connection, tenant: &str) -> Result<Option<Value>> {
    let first = db
        .query_row(
            "SELECT payload FROM audit WHERE tenant=?1 AND position=1",
            [tenant],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(raw) = first else { return Ok(None) };
    let first: Value = serde_json::from_str(&raw)?;
    Ok((first["kind"] == "retirementCustodian").then(|| first["evidence"].clone()))
}

impl Journal {
    /// Authorize one independent custodian for a new SQLite enrollment.
    /// A prior enrollment can neither replace nor add a key on restart.
    pub fn enroll_with_retirement_key(
        &self,
        a: &Authority,
        key: Option<&VerifyingKey>,
    ) -> Result<()> {
        ensure!(
            !a.tenant.is_empty() && a.account == format!("inventory/{}", a.tenant),
            "invalid tenant binding"
        );
        ensure!(self.is_local(), "provision PostgreSQL tenants separately");
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let created = tx.execute(
            "INSERT OR IGNORE INTO sites(tenant,facts) VALUES(?1,?2)",
            params![a.tenant, serde_json::to_string(a)?],
        )? == 1;
        let old = pin(&tx, &a.tenant)?;
        if created {
            ensure!(old.is_none(), "orphaned retirement enrollment");
            if let Some(key) = key {
                ensure!(!key.is_weak(), "weak retirement key");
                let mut id = [0; 32];
                getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("enrollment entropy"))?;
                let site = Site {
                    db: &tx,
                    a: a.clone(),
                    now: i64::try_from(crate::identity::now()?)?,
                    generation: 1,
                    locked: false,
                    vault: None,
                    activated: None,
                };
                site.event(
                    "retirementCustodian",
                    json!({"publicKey":hex::encode(key.as_bytes()),"enrollmentId":hex::encode(id)}),
                )?;
            }
        } else {
            let raw = tx.query_row(
                "SELECT facts FROM sites WHERE tenant=?1",
                [&a.tenant],
                |r| r.get::<_, String>(0),
            )?;
            require_active(&raw)?;
            ensure!(
                match (old, key) {
                    (None, None) => true,
                    (Some(pin), Some(key)) => pin["publicKey"] == hex::encode(key.as_bytes()),
                    _ => false,
                },
                "retirement custodian cannot be added, removed or replaced"
            );
        }
        tx.commit()?;
        Ok(())
    }
}
