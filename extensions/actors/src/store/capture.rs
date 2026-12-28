//! Optional inventory evidence. Only typed projections can cross the vault
//! boundary. The actor journal retains opaque references and access events.
use super::*;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::fs;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Detailed,
    Forensic,
}

/// An operator may authorize exactly one scope per installation. The same
/// policy and classes must be in the human-reviewed intent before issue.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Policy {
    pub tenant: String,
    pub level: Level,
    pub purpose: String,
    pub readers: Set<String>,
    pub retention_seconds: i64,
    pub required: bool,
    pub subject: String,
    pub order: String,
    pub sku: String,
    pub warehouse: String,
    pub inputs: bool,
    pub outputs: bool,
}
impl Policy {
    pub fn validate(&self, tenant: &str) -> Result<()> {
        ensure!(
            self.tenant == tenant
                && self.purpose == "inventoryDispute"
                && !self.readers.is_empty()
                && self.readers.len() <= 16
                && (1..=86400 * 30).contains(&self.retention_seconds)
                && self
                    .readers
                    .iter()
                    .all(|r| r.strip_prefix("user/").is_some_and(crate::api::valid_id))
                && self
                    .subject
                    .strip_prefix("user/")
                    .is_some_and(crate::api::valid_id)
                && self.order == "R-17"
                && self.sku == "SKU-42"
                && matches!(self.warehouse.as_str(), "West" | "East")
                && (self.inputs || self.outputs)
                && (!self.required || self.inputs),
            "unsupported inventory capture scope"
        );
        Ok(())
    }
    fn matches(&self, o: &Operation) -> bool {
        let p = &o.proposal;
        self.tenant == o.intent["tenant"]
            && self.subject == o.subject
            && self.order == p.target.order
            && self.sku == p.arguments.sku
            && self.warehouse == p.target.warehouse
            && p.action == "inventory.reserve@1"
            && p.purpose.id == "fulfil-R-17"
    }
}

pub struct Vault {
    pub policy: Policy,
    db: Connection,
    key: LessSafeKey,
}
impl Vault {
    pub fn open(path: &Path, key_path: &Path, tenant: &str, policy: Policy) -> Result<Self> {
        policy.validate(tenant)?;
        let mut key = [0; 32];
        hex::decode_to_slice(fs::read_to_string(key_path)?.trim(), &mut key)?;
        let unbound = UnboundKey::new(&AES_256_GCM, &key)
            .map_err(|_| anyhow::anyhow!("audit encryption key"))?;
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS captures(
                tenant TEXT, reference TEXT, expires INTEGER NOT NULL, nonce BLOB NOT NULL,
                ciphertext BLOB NOT NULL, PRIMARY KEY(tenant,reference)) STRICT;
            CREATE INDEX IF NOT EXISTS capture_expiry ON captures(tenant,expires);",
        )?;
        Ok(Self {
            policy,
            db,
            key: LessSafeKey::new(unbound),
        })
    }
    pub fn purge(&self, now: i64) -> Result<usize> {
        Ok(self.db.execute(
            "DELETE FROM captures WHERE tenant=?1 AND expires<=?2",
            params![self.policy.tenant, now],
        )?)
    }
    fn aad(&self, reference: &str, o: &Operation, expires: i64) -> Result<Vec<u8>> {
        Ok(serde_jcs::to_vec(&(
            "actors-inventory-evidence-v1",
            &self.policy,
            reference,
            &o.id,
            &o.digest,
            expires,
        ))?)
    }
    fn project(&self, o: &Operation, output: Option<&Value>) -> Result<Value> {
        ensure!(self.policy.matches(o), "capture outside authorized scope");
        let mut record = json!({"action":o.proposal.action,"phase":if output.is_some(){"output"}else{"input"},
            "revision":o.proposal.target.revision,"status":o.status});
        if self.policy.level == Level::Forensic {
            // No raw request, provider response, headers, free text, command
            // line, reasoning or secret reference is a legal projection.
            record["fields"] = if let Some(balance) = output {
                json!({"spentMicros":balance["spentMicros"].as_u64().context("unverified cost")?,
                   "settledUnits":balance["settledUnits"].as_u64().context("unverified quantity")?})
            } else {
                json!({"order":self.policy.order,"warehouse":self.policy.warehouse,"sku":self.policy.sku,
                    "quantity":o.proposal.arguments.quantity})
            };
        }
        Ok(record)
    }
    fn store(&self, now: i64, o: &Operation, output: Option<&Value>) -> Result<String> {
        let mut plain = serde_json::to_vec(&self.project(o, output)?)?;
        let expires = now
            .checked_add(self.policy.retention_seconds)
            .context("invalid evidence expiry")?;
        let mut id = [0; 24];
        let mut nonce = [0; 12];
        getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("audit reference entropy"))?;
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("audit nonce entropy"))?;
        let reference = hex::encode(id);
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(self.aad(&reference, o, expires)?),
                &mut plain,
            )
            .map_err(|_| anyhow::anyhow!("evidence encryption failed"))?;
        self.db.execute(
            "INSERT INTO captures VALUES(?1,?2,?3,?4,?5)",
            params![self.policy.tenant, reference, expires, nonce, plain],
        )?;
        Ok(reference)
    }
    fn load(&self, now: i64, o: &Operation, reference: &str) -> Result<Value> {
        let (expires,nonce,mut data):(i64,[u8;12],Vec<u8>)=self.db.query_row(
            "SELECT expires,nonce,ciphertext FROM captures WHERE tenant=?1 AND reference=?2 AND expires>?3",
            params![self.policy.tenant,reference,now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let plain = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(self.aad(reference, o, expires)?),
                &mut data,
            )
            .map_err(|_| anyhow::anyhow!("unverified evidence"))?;
        Ok(
            json!({"reference":reference,"expiresAt":expires,"record":crate::api::parse_object(plain)?}),
        )
    }
}
impl Journal {
    pub fn attach_vault(&mut self, vault: Vault) -> Result<()> {
        ensure!(
            self.is_local() && self.db.path() != vault.db.path(),
            "evidence requires separate storage"
        );
        self.vault = Some(vault);
        Ok(())
    }
}
impl Site<'_> {
    pub(crate) fn capture_terms(&self) -> Value {
        self.vault
            .filter(|v| v.policy.tenant == self.a.tenant)
            .map(|v| json!({"policy":v.policy,"delete":"purgeAtExpiry"}))
            .unwrap_or_else(|| json!({"level":"essential"}))
    }
    pub(super) fn capture(&self, o: &mut Operation, output: bool) -> Result<()> {
        let Some(v) = self.vault.filter(|v| v.policy.tenant == self.a.tenant) else {
            return Ok(());
        };
        if o.intent["capture"] != self.capture_terms()
            || !(if output {
                v.policy.outputs
            } else {
                v.policy.inputs
            })
        {
            return Ok(());
        }
        let balance = if output {
            Some(self.balance(&o.id)?)
        } else {
            None
        };
        match v.store(self.now, o, balance.as_ref()) {
            Ok(reference) => {
                self.event(
                    "captured",
                    json!({"operation":o.id,"reference":reference,"level":v.policy.level}),
                )?;
                o.captures.push(reference);
            }
            Err(_) if v.policy.required && !output => {
                anyhow::bail!("required evidence unavailable")
            }
            // Settlement remains authoritative even during an outage in
            // optional storage. Never lose a receipt to a failed capture.
            Err(_) => self.event("captureOmitted", json!({"operation":o.id,"output":output}))?,
        }
        Ok(())
    }
    /// The caller must return data only after Journal::write commits the
    /// access record, including for an empty or refused read.
    pub fn evidence_for(&self, caller: &Caller, id: &str) -> Result<Option<Vec<Value>>> {
        let result = (|| -> Result<Vec<Value>> {
            let v = self.vault.context("vault disabled")?;
            ensure!(
                caller.tenant == self.a.tenant
                    && v.policy.tenant == caller.tenant
                    && caller.fresh
                    && matches!(caller.role.as_str(), "owner" | "reviewer")
                    && self.a.human(&caller.subject)
                    && v.policy.readers.contains(&caller.subject)
                    && ((caller.role == "owner"
                        && self.a.owners.get(SUPPORT) == Some(&caller.subject))
                        || (caller.role == "reviewer"
                            && self.a.reviewers.contains(&caller.subject))),
                "unauthorized evidence reader"
            );
            let o = self.get(id)?;
            ensure!(
                o.intent["capture"] == self.capture_terms() && v.policy.matches(&o),
                "scope changed"
            );
            o.captures.iter().map(|r| v.load(self.now, &o, r)).collect()
        })()
        .ok();
        self.event(
            "captureRead",
            json!({"operation":id,"reader":caller.subject,"allowed":result.is_some()}),
        )?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        contract::{CASES, verify_cases},
        inventory::Inventory,
        policy::Engine,
        rehearsal::proposal,
    };

    fn policy(tenant: &str, level: Level) -> Policy {
        Policy {
            tenant: tenant.into(),
            level,
            purpose: "inventoryDispute".into(),
            readers: Set::from(["user/lee".into()]),
            retention_seconds: 60,
            required: true,
            subject: "user/ana".into(),
            order: "R-17".into(),
            sku: "SKU-42".into(),
            warehouse: "West".into(),
            inputs: true,
            outputs: true,
        }
    }
    fn reviewer(tenant: &str) -> Caller {
        Caller {
            tenant: tenant.into(),
            subject: "user/lee".into(),
            role: "reviewer".into(),
            fresh: true,
        }
    }
    #[test]
    fn encrypted_capture_is_scoped_expires_and_never_exports_request_keys() -> Result<()> {
        let root = tempfile::tempdir()?;
        let f = &verify_cases(CASES)?["fixture"];
        let mut db = Journal::open(&root.path().join("journal"))?;
        let inventory = Inventory::open(&root.path().join("inventory"))?;
        let vault_file = root.path().join("separate");
        let key = root.path().join("key");
        for (tenant, level, seed) in [
            ("shop-8", Level::Forensic, 11),
            ("shop-9", Level::Detailed, 12),
        ] {
            let mut a = Authority::fixture(f, Engine::Cel)?;
            a.tenant = tenant.into();
            a.account = format!("inventory/{tenant}");
            db.enroll(&a)?;
            fs::write(&key, hex::encode([seed; 32]))?;
            db.attach_vault(Vault::open(
                &vault_file,
                &key,
                tenant,
                policy(tenant, level),
            )?)?;
            let order = db.write(tenant, 100, |s| {
                let mut p = proposal(f)?;
                p.request_key = "never-export-synthetic-credential".into();
                let mut o = s.propose("same", "user/ana", p.clone(), "job")?;
                let pin = o.digest.clone();
                assert!(s.decide(&mut o, "user/lee", 1, &pin, "approve", true)?);
                assert!(s.claim(&mut o, &p, "job", Gate::Immediate)?);
                Ok(o.order())
            })?;
            let receipt = inventory.deliver(&order)?;
            db.write(tenant, 102, |s| {
                let mut o = s.get("same")?;
                assert!(s.receipt(&mut o, &receipt)?);
                assert!(s.evidence_for(&reviewer("unrelated"), "same")?.is_none());
                let mut stale = reviewer(tenant);
                stale.fresh = false;
                assert!(s.evidence_for(&stale, "same")?.is_none());
                let records = s.evidence_for(&reviewer(tenant), "same")?.unwrap();
                assert_eq!(records.len(), 2);
                assert_eq!(
                    records[0]["record"]["fields"].is_object(),
                    level == Level::Forensic
                );
                if level == Level::Forensic {
                    assert_eq!(records[1]["record"]["fields"]["settledUnits"], 3);
                }
                s.event(
                    "governanceProposed",
                    json!({"reason":"never-export-justification",
                    "amendment":{"catalog":{"revision":9,"source":"never-export-policy"}}}),
                )?;
                assert!(!json!(records).to_string().contains("never-export"));
                assert!(!s.events(0)?.to_string().contains("never-export"));
                Ok(())
            })?;
        }
        let disk = String::from_utf8_lossy(&fs::read(&vault_file)?).to_string();
        for token in [
            "never-export",
            "SKU-42",
            "inventory.reserve@1",
            "spentMicros",
        ] {
            assert!(!disk.contains(token));
        }
        db.write("shop-9", 200, |s| {
            assert!(s.evidence_for(&reviewer("shop-9"), "same")?.is_none());
            assert_eq!(s.balance("same")?["claims"], 1);
            assert_eq!(s.balance("same")?["settledUnits"], 3);
            Ok(())
        })?;
        let vault = db.vault.as_ref().unwrap();
        let remaining: String =
            vault
                .db
                .query_row("SELECT group_concat(tenant) FROM captures", [], |r| {
                    r.get(0)
                })?;
        assert_eq!(remaining, "shop-8,shop-8");
        Ok(())
    }

    #[test]
    fn failed_redaction_blocks_required_issue_and_omits_optional_material() -> Result<()> {
        let f = &verify_cases(CASES)?["fixture"];
        for required in [false, true] {
            let root = tempfile::tempdir()?;
            let mut db = Journal::open(&root.path().join("journal"))?;
            db.enroll(&Authority::fixture(f, Engine::Cel)?)?;
            let key = root.path().join("key");
            fs::write(&key, hex::encode([41; 32]))?;
            let mut terms = policy("shop-8", Level::Forensic);
            terms.required = required;
            terms.warehouse = "East".into();
            db.attach_vault(Vault::open(
                &root.path().join("separate"),
                &key,
                "shop-8",
                terms,
            )?)?;
            let result = db.write("shop-8", 100, |s| {
                let p = proposal(f)?;
                let mut o = s.propose("op", "user/ana", p.clone(), "job")?;
                let pin = o.digest.clone();
                assert!(s.decide(&mut o, "user/lee", 1, &pin, "approve", true)?);
                s.claim(&mut o, &p, "job", Gate::Immediate)
            });
            if required {
                assert!(result.is_err())
            } else {
                assert!(result?)
            }
            db.write("shop-8", 101, |s| {
                assert_eq!(s.balance("op")?["claims"], if required { 0 } else { 1 });
                assert_eq!(
                    s.events(0)?.to_string().contains("captureOmitted"),
                    !required
                );
                Ok(())
            })?;
        }
        Ok(())
    }
}
