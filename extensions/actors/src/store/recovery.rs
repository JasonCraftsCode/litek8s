//! Offline evidence for the synthetic inventory trial. Signing keys and
//! checkpoint custody belong outside the coordinator's rollback domain.

pub mod operator;
use super::{Journal, Site};
use crate::{
    contract::digest,
    domain::{Authority, INVENTORY, STOCK, SUPPORT},
    inventory::{Cursor, Inventory},
};
use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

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
    pub(crate) fn message(&self) -> Result<Vec<u8>> {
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

pub(super) fn read_audit(db: &Connection, tenant: &str) -> Result<(Vec<Value>, String)> {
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

// An allow-list for schema 2. Only these columns cross the trust boundary,
// and the destination tenant is always supplied by the operator. Replay
// attempt_events *after* the trigger on actor_attempts has run.
pub(super) const TABLES: &[(&str, &str)] = &[
    (
        "operations",
        "id,scope,request_key,subject,attempt,state,data",
    ),
    (
        "balances",
        "op,payer,order_id,sku,held,spent,units,settled,issued",
    ),
    ("receipts", "account,id,op,evidence"),
    ("sources", "attempt,source"),
    ("children", "root,request_key,owner,reserved,retired"),
    ("changes", "id,actor,candidate,revision,accepted"),
    ("child_templates", "root,revision,body"),
    (
        "child_instances",
        "id,root,parent,revision,expires,retired,compute_ms,micros,body",
    ),
    ("child_actions", "caller,scope,request_key,digest,result"),
    (
        "actor_attempts",
        "attempt,run,generation,revision,active,record",
    ),
    ("attempt_events", "sequence,record"),
    ("gateway_nonces", "nonce,expires"),
    ("review_runs", "run,record"),
];

/// A missing ledger must not be interpreted as an empty budget. Prepare
/// all recovery projections before admitting work, even on an existing v2 DB.
pub(super) fn check_schema(db: &Connection) -> Result<()> {
    for &(table, columns) in TABLES {
        db.prepare(&format!("SELECT tenant,{columns} FROM {table} LIMIT 0"))
            .with_context(|| format!("invalid journal schema for {table}"))?;
    }
    db.prepare("SELECT tenant,facts,generation,locked FROM sites LIMIT 0")?;
    db.prepare("SELECT tenant,position,previous,digest,payload FROM audit LIMIT 0")?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    facts: String,
    inventory: Cursor,
    tables: BTreeMap<String, String>,
}

impl Image {
    fn capture(site: &Site<'_>, inventory: Cursor) -> Result<Self> {
        let mut tables = BTreeMap::new();
        for &(table, columns) in TABLES {
            let sql = format!(
                "SELECT json_group_array(json_array({columns})) FROM {table} WHERE tenant=?1"
            );
            tables.insert(
                table.to_owned(),
                site.db.query_row(&sql, [&site.a.tenant], |r| r.get(0))?,
            );
        }
        Ok(Self {
            facts: serde_json::to_string(&site.a)?,
            inventory,
            tables,
        })
    }

    fn install(&self, db: &Connection, tenant: &str) -> Result<()> {
        // Drop dependent rows before their operations. The immutable audit
        // prefix is verified and extended separately.
        db.execute("DELETE FROM receipts WHERE tenant=?1", [tenant])?;
        for &(table, columns) in TABLES {
            db.execute(&format!("DELETE FROM {table} WHERE tenant=?1"), [tenant])?;
            // Older sealed images predate review runs. The state check
            // below also requires one record per audited review.
            if table == "review_runs" && !self.tables.contains_key(table) {
                continue;
            }
            let fields = columns
                .split(',')
                .enumerate()
                .map(|(i, _)| format!("value ->> {i}"))
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "INSERT INTO {table}(tenant,{columns}) SELECT ?1,{fields} FROM json_each(?2)"
            );
            db.execute(
                &sql,
                params![
                    tenant,
                    self.tables.get(table).context("missing recovery table")?
                ],
            )?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    image: Image,
    evidence: Evidence,
}

/// Single independent, durable custodian for the offline trial. Use a
/// different file from either database and never restore it from their
/// backups. Only the operator has access to this file and the signing key.
pub struct Custody(Connection);

impl Custody {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path).context("open recovery custody")?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS cutovers(
                 tenant TEXT PRIMARY KEY, generation INTEGER NOT NULL,
                 activated INTEGER NOT NULL CHECK(activated IN(0,1)), archive TEXT NOT NULL
             ) STRICT;",
        )?;
        Ok(Self(db))
    }

    /// Planned cutover only. Drain the connector, retire the old credentials
    /// and stop runners first. The old journal stays locked permanently.
    pub fn seal(
        &mut self,
        journal: &mut Journal,
        tenant: &str,
        now: i64,
        inventory: &Inventory,
        signer: &SigningKey,
    ) -> Result<Checkpoint> {
        let custody = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            journal.db.execute(
                "UPDATE sites SET locked=1 WHERE tenant=?1 AND locked=0",
                [tenant]
            )? == 1,
            "unknown or already locked source"
        );
        let checkpoint = journal.write(tenant, now, |site| {
            let generation = site
                .generation
                .checked_add(1)
                .context("generation exhausted")?;
            let previous = custody
                .query_row(
                    "SELECT generation,activated FROM cutovers WHERE tenant=?1",
                    [tenant],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
                )
                .optional()?
                .unwrap_or((1, true));
            ensure!(previous == (site.generation, true), "stale recovery source");
            let account = &site.a.account;
            inventory.fence(tenant, account, generation)?;
            let start = inventory.snapshot(tenant, account)?;
            ensure!(start.generation == generation, "inventory fence not proven");
            let active: bool = site.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM actor_attempts WHERE tenant=?1 AND active=1)",
                [tenant],
                |r| r.get(0),
            )?;
            ensure!(!active, "runner still active");
            let image = Image::capture(site, start)?;
            site.event("recoverySeal", json!({"imageDigest":digest(&image)?}))?;
            let evidence = site.export_evidence(signer)?;
            let checkpoint = evidence.checkpoint.clone();
            custody.execute(
                "INSERT OR REPLACE INTO cutovers VALUES(?1,?2,0,?3)",
                params![
                    tenant,
                    generation,
                    serde_json::to_string(&Archive { image, evidence })?
                ],
            )?;
            Ok(checkpoint)
        })?;
        custody.commit()?;
        Ok(checkpoint)
    }

    /// Open the backup offline and call this before starting any service.
    /// Supply live authority from the trusted directory, never from the
    /// backup. Every failure leaves the tenant (including shared budgets and
    /// unknown operation IDs) locked. Reconciliation remains available.
    /// Configure the replacement connector and Inventory with the returned
    /// generation and fresh credentials only after this commits.
    pub fn recover(
        &mut self,
        target: &mut Journal,
        tenant: &str,
        now: i64,
        inventory: &Inventory,
        key: &VerifyingKey,
        live: &Authority,
    ) -> Result<i64> {
        // Commit the hold independently, before reading any recovery input.
        ensure!(
            target
                .db
                .execute("UPDATE sites SET locked=1 WHERE tenant=?1", [tenant])?
                == 1,
            "unknown recovery tenant"
        );
        let custody = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        target
            .write(tenant, now, |old| {
                ensure!(old.locked, "missing recovery lock");
                let record = custody
                    .query_row(
                        "SELECT generation,activated,archive FROM cutovers WHERE tenant=?1",
                        [tenant],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, bool>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((fence, activated, raw)) = record else {
                    // Unplanned outage. Retire the backup's writer even
                    // when no independent final sequence is available.
                    let fence = old
                        .generation
                        .checked_add(1)
                        .context("generation exhausted")?;
                    inventory.fence(tenant, &old.a.account, fence)?;
                    bail!("missing final authority checkpoint");
                };
                ensure!(
                    !activated && fence > old.generation,
                    "stale or consumed cutover"
                );
                inventory.fence(tenant, &old.a.account, fence)?;
                let archive: Archive = serde_json::from_str(&raw)?;
                archive.verify(tenant, fence, key, live, now)?;
                let start = &archive.image.inventory;
                ensure!(
                    *start == inventory.snapshot(tenant, &start.provider_account)?,
                    "inventory history changed or rolled back"
                );
                archive.extend_audit(old.db, tenant)?;
                archive.image.install(old.db, tenant)?;
                let generation = fence.checked_add(1).context("generation exhausted")?;
                let site = Site {
                    db: old.db,
                    a: live.clone(),
                    now,
                    generation,
                    locked: true,
                    activated: None,
                    vault: None,
                };
                check_state(&site, &archive.evidence.events)?;
                reconcile(&site, inventory, start.clone())?;
                site.event(
                    "recovered",
                    json!({
                        "generation": generation,
                        "inventory": start,
                        "checkpoint": archive.evidence.checkpoint.digest
                    }),
                )?;
                let updated = old.db.execute(
                    "UPDATE sites SET facts=?2,generation=?3,locked=0 WHERE tenant=?1 AND locked=1",
                    params![tenant, archive.image.facts, generation],
                )?;
                ensure!(updated == 1, "lost recovery lock");
                // Retire the recovery generation too. Even a copied signed
                // export is now stale at Inventory. Consume custody BEFORE
                // committing the journal. A crash between commits costs
                // availability, never two writers with the same generation.
                inventory.fence(tenant, &start.provider_account, generation)?;
                custody.execute(
                    "UPDATE cutovers SET activated=1,generation=?2 WHERE tenant=?1",
                    params![tenant, generation],
                )?;
                custody.commit()?;
                Ok(generation)
            })
            .context("recovery hold")
    }
}

// Catch a damaged source, e.g. a missing hold on an unsent claim.
// Inventory alone cannot reveal a missing row for that operation.
pub(super) fn check_state(site: &Site<'_>, events: &[Value]) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut children = BTreeSet::new();
    let mut reviews = BTreeSet::new();
    let mut authority_checked = false;
    for event in events.iter().rev() {
        let entry = &event["evidence"];
        if let Some(expected) = entry.get("reviewRecordDigest") {
            let id = entry["run"].as_str().context("missing review run")?;
            if reviews.insert(id) {
                let raw: String = site.db.query_row(
                    "SELECT record FROM review_runs WHERE tenant=?1 AND run=?2",
                    params![site.a.tenant, id],
                    |row| row.get(0),
                )?;
                ensure!(
                    *expected == digest(&crate::api::parse_object(raw.as_bytes())?)?,
                    "review ledger history gap"
                );
            }
        }
        if !authority_checked && event["kind"] == "authority" {
            ensure!(
                entry["factsDigest"] == digest(&site.a)?,
                "authority history gap"
            );
            authority_checked = true;
        }
        if matches!(
            event["kind"].as_str(),
            Some("childLifecycle" | "childSettled")
        ) && !entry["childAccounting"].is_null()
        {
            let record = &entry["childAccounting"];
            let id = record["child"].as_str().context("missing child id")?;
            if children.insert(id) {
                ensure!(
                    *record == site.child_accounting(id)?,
                    "child reservation history gap"
                );
            }
        }
        if entry["balances"].is_null() {
            continue;
        }
        let id = entry["operation"]
            .as_str()
            .context("missing audited operation")?;
        if seen.insert(id) {
            let op = site.get(id)?;
            ensure!(
                op.id == id
                    && entry["digest"] == op.digest
                    && digest(&op.intent)? == op.digest
                    && entry["revision"] == op.revision
                    && entry["status"] == op.status
                    && entry["review"] == json!(op.vote)
                    && entry
                        .get("priorReviews")
                        .cloned()
                        .unwrap_or_else(|| json!([]))
                        == json!(op.prior_reviews)
                    && entry["balances"] == site.balance(id)?,
                "operation or ledger history gap"
            );
        }
    }
    let count: i64 = site.db.query_row(
        "SELECT count(*) FROM operations WHERE tenant=?1",
        [&site.a.tenant],
        |r| r.get(0),
    )?;
    ensure!(count == i64::try_from(seen.len())?, "unaudited operation");
    let review_count: i64 = site.db.query_row(
        "SELECT count(*) FROM review_runs WHERE tenant=?1",
        [&site.a.tenant],
        |r| r.get(0),
    )?;
    ensure!(
        review_count == i64::try_from(reviews.len())?,
        "unaudited review"
    );
    let child_count: i64 = site.db.query_row(
        "SELECT count(*) FROM child_instances WHERE tenant=?1",
        [&site.a.tenant],
        |r| r.get(0),
    )?;
    ensure!(
        child_count == i64::try_from(children.len())?,
        "unaudited child"
    );
    Ok(())
}

impl Archive {
    fn verify(
        &self,
        tenant: &str,
        generation: i64,
        key: &VerifyingKey,
        live: &Authority,
        now: i64,
    ) -> Result<()> {
        self.evidence.verify(tenant, key)?;
        let seal = self
            .evidence
            .events
            .last()
            .context("missing final authority seal")?;
        let start = &self.image.inventory;
        ensure!(
            self.evidence.checkpoint.generation.checked_add(1) == Some(generation)
                && seal["kind"] == "recoverySeal"
                && seal["evidence"]["imageDigest"] == digest(&self.image)?
                && start.generation == generation
                && start.tenant == tenant
                && start.provider_account == live.account
                && start.position == 0
                && start.hash.is_empty(),
            "wrong or incomplete recovery image"
        );
        // A verified suspension is itself revocation evidence. Restore
        // that status verbatim so ordinary authorization continues to deny.
        ensure!(
            live.tenant == tenant
                && self.image.facts == serde_json::to_string(live)?
                && live.revision >= live.minimum
                && now < live.expires
                && [SUPPORT, STOCK, INVENTORY]
                    .iter()
                    .all(|id| live.accepted(id)),
            "authority changed, inactive or stale"
        );
        live.graph.validate(SUPPORT)
    }

    fn extend_audit(&self, db: &Connection, tenant: &str) -> Result<()> {
        let (prefix, _) = read_audit(db, tenant)?;
        ensure!(
            self.evidence.events.starts_with(&prefix),
            "divergent backup history"
        );
        let mut insert = db.prepare("INSERT INTO audit VALUES(?1,?2,?3,?4,?5)")?;
        for event in &self.evidence.events[prefix.len()..] {
            insert.execute(params![
                tenant,
                event["position"].as_i64(),
                event["previous"].as_str(),
                digest(event)?,
                event.to_string()
            ])?;
        }
        Ok(())
    }
}

fn reconcile(site: &Site<'_>, inventory: &Inventory, mut cursor: Cursor) -> Result<()> {
    while !cursor.complete() {
        let page = inventory.list(&cursor, 64)?;
        page.verify(&cursor)?;
        for receipt in page.receipts {
            let id = receipt["operationId"]
                .as_str()
                .context("missing operation id")?;
            let mut op = site.get(id)?;
            ensure!(
                site.receipt(&mut op, &receipt)?
                    && matches!(op.status.as_str(), "closed" | "completed"),
                "unmatched inventory outcome"
            );
        }
        cursor = page.cursor;
    }
    // Lookup absence never releases a hold. Conversely every accepted
    // receipt, including each zero marker, needs a matching provider entry.
    let settled: i64 = site.db.query_row(
        "SELECT count(DISTINCT op) FROM receipts WHERE tenant=?1",
        [&site.a.tenant],
        |r| r.get(0),
    )?;
    ensure!(
        settled == cursor.end,
        "inventory does not cover confirmed receipts"
    );
    let latest = inventory.snapshot(&site.a.tenant, &site.a.account)?;
    ensure!(
        latest.generation == cursor.generation
            && latest.end == cursor.end
            && latest.end_hash == cursor.end_hash,
        "inventory changed during recovery"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        contract::{CASES, Proposal},
        policy::Engine,
        store::Gate,
    };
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
    fn review_history_detects_corrupt_state_and_missing_reservations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let a = fixture()?;
        let tenant = &a.tenant;
        let mut journal = Journal::open(&path)?;
        journal.enroll(&a)?;
        let record = json!({"session":{"pending":"unresolved"}});
        journal.write(tenant, 100, |s| {
            s.db.execute(
                "INSERT INTO review_runs VALUES(?1,'review-a',?2)",
                params![tenant, record.to_string()],
            )?;
            s.event(
                "reviewRequested",
                json!({"run":"review-a","reviewRecordDigest":digest(&record)?}),
            )?;
            let (events, _) = read_audit(s.db, tenant)?;
            check_state(s, &events)?;
            s.db.execute(
                "UPDATE review_runs SET record='{}' WHERE tenant=?1",
                [tenant],
            )?;
            assert!(check_state(s, &events).is_err());
            Ok(())
        })?;
        journal.db.execute_batch("DROP TABLE review_runs")?;
        drop(journal);
        assert!(Journal::open(&path).is_err());
        Ok(())
    }

    #[test]
    fn upgrade_retains_reservations_and_recovers_descendant_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let a = fixture()?;
        let tenant = &a.tenant;
        let v1 = Connection::open(&path)?;
        v1.execute_batch(include_str!("../../migrations/001.sql"))?;
        v1.execute(
            "INSERT INTO sites(tenant,facts) VALUES(?1,?2)",
            params![tenant, serde_json::to_string(&a)?],
        )?;
        v1.execute(
            "INSERT INTO children VALUES(?1,?2,'old','user/mira',1,0)",
            params![tenant, SUPPORT],
        )?;
        drop(v1);
        let inventory = Inventory::open(&dir.path().join("inventory"))?;
        let mut journal = Journal::open(&path)?;
        assert_eq!(
            journal
                .db
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
            2
        );
        let cursor = inventory.snapshot(tenant, &a.account)?;
        let image = journal.write(tenant, 12, |s| {
            assert_eq!(s.children()?.0, 1);
            // Distinct sentinel values detect dropped or reordered columns in
            // the recovery allow-list independently of the template evaluator.
            s.db.execute(
                "INSERT INTO child_templates VALUES(?1,?2,7,'{}')",
                params![tenant, SUPPORT],
            )?;
            s.db.execute(
                "INSERT INTO child_instances VALUES(?1,'new',?2,?2,7,80,1,21,12,'{}')",
                params![tenant, SUPPORT],
            )?;
            s.db.execute(
                "INSERT INTO child_actions VALUES(?1,?2,'create','k','digest','{}')",
                params![tenant, SUPPORT],
            )?;
            Image::capture(s, cursor.clone())
        })?;
        drop(journal);
        let mut reopened = Journal::open(&path)?;
        reopened.write(tenant, 13, |s| {
            for table in ["child_instances", "child_actions", "child_templates"] {
                s.db.execute(&format!("DELETE FROM {table} WHERE tenant=?1"), [tenant])?;
            }
            image.install(s.db, tenant)?;
            assert_eq!(Image::capture(s, cursor)?.tables, image.tables);
            Ok(())
        })?;
        reopened.db.execute_batch("DROP TABLE child_instances")?;
        drop(reopened);
        assert!(Journal::open(&path).is_err());
        Ok(())
    }

    #[test]
    fn failed_upgrade_rolls_back_every_table_and_version() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let db = Connection::open(&path)?;
        db.execute_batch(include_str!("../../migrations/001.sql"))?;
        db.execute_batch("CREATE TABLE child_actions(tenant TEXT)")?;
        assert!(Journal::open(&path).is_err());
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(db.prepare("SELECT * FROM child_templates").is_err());
        db.execute_batch("DROP TABLE child_actions; PRAGMA user_version=3")?;
        assert!(Journal::open(&path).is_err());
        Ok(())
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
            let first = site.events(0)?;
            assert_eq!(first["cursor"], 256);
            let next = site.events(256)?;
            assert_eq!(next["items"][0]["event"]["previous"], first["head"]);
            assert_eq!(next["cursor"], 260);
            assert!(site.events(261).is_err());
            assert!(site.events(-1).is_err());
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
        assert!(journal.write(&a.tenant, 11, |s| s.events(260)).is_err());
        assert!(
            journal
                .write(&a.tenant, 11, |s| s.export_evidence(&signer))
                .is_err()
        );
        Ok(())
    }
    const ATTEMPT: &str = "attempt-2";
    const ANA: &str = "user/ana";

    fn proposal(key: &str, quantity: u64) -> Result<Proposal> {
        let mut p = crate::rehearsal::proposal(&serde_json::from_str::<Value>(CASES)?["fixture"])?;
        p.request_key = key.into();
        p.arguments.quantity = quantity;
        Ok(p)
    }

    fn issue(j: &mut Journal, tenant: &str, id: &str, quantity: u64) -> Result<Value> {
        let p = proposal(id, quantity)?;
        j.write(tenant, 10, |s| {
            let mut op = s.propose(id, ANA, p.clone(), ATTEMPT)?;
            let (revision, digest) = (op.revision, op.digest.clone());
            assert!(s.decide(&mut op, "user/lee", revision, &digest, "approve", true)?);
            assert!(s.claim(&mut op, &p, ATTEMPT, Gate::Immediate)?);
            Ok(op.order())
        })
    }

    fn backup(db: &Connection, path: &Path) -> Result<()> {
        db.backup("main", path, None::<fn(rusqlite::backup::Progress)>)?;
        Ok(())
    }

    fn held(path: &Path, tenant: &str) -> Result<()> {
        Journal::open(path)?.write(tenant, 20, |s| {
            assert!(s.locked);
            assert!(s.get("op41").is_err(), "partial import");
            assert!(
                s.propose("new", ANA, proposal("fresh", 1)?, ATTEMPT)
                    .is_err()
            );
            assert!(s.child("other", 2).is_err());
            Ok(())
        })
    }

    #[test]
    fn offline_rehearsal_recovers_missing_op41_and_late_revocation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = |name| dir.path().join(name);
        let a = fixture()?;
        let tenant = &a.tenant;
        let mut journal = Journal::open(&path("source"))?;
        journal.enroll(&a)?;
        let key = signer();
        let public = key.verifying_key();
        let periodic = journal.write(tenant, 1, |s| {
            s.read(ATTEMPT, "catalog", SUPPORT)?;
            s.export_evidence(&key)
        })?;
        backup(&journal.db, &path("backup"))?;
        let mut stale = Journal::open(&path("source"))?;
        let inventory = Inventory::open(&path("inventory"))?;
        let order = issue(&mut journal, tenant, "op41", 3)?;
        let receipt = inventory.deliver(&order)?;
        journal.write(tenant, 11, |s| {
            assert!(s.receipt(&mut s.get("op41")?, &receipt)?);
            Ok(())
        })?;
        let live = journal.write(tenant, 12, |s| {
            s.a.change_ownership(SUPPORT, "user/ren")?;
            s.a.permit_warehouse(STOCK, "West", false, 28);
            s.a.revision_of_grants += 1;
            assert!(s.child("reserved", 1)?);
            Ok(s.a.clone())
        })?;
        let seal =
            Custody::open(&path("custody"))?.seal(&mut journal, tenant, 13, &inventory, &key)?;
        assert!(seal.position > periodic.checkpoint.position);
        assert!(inventory.deliver(&order).is_err());
        assert!(inventory.close(&order).is_err());
        stale.write(tenant, 14, |s| {
            assert!(s.locked);
            assert!(
                s.propose("op42", ANA, proposal("other", 1)?, ATTEMPT)
                    .is_err()
            );
            Ok(())
        })?;

        let mut target = Journal::open(&path("backup"))?;
        backup(&target.db, &path("duplicate"))?;
        let mut custody = Custody::open(&path("custody"))?;
        let mut recover = |custody: &mut Custody, current: &Authority| {
            custody.recover(&mut target, tenant, 20, &inventory, &public, current)
        };
        // A missing final checkpoint, even with a valid signed periodic
        // prefix, must not enable this backup.
        let mut missing = Custody::open(&path("empty"))?;
        assert!(recover(&mut missing, &live).is_err());
        held(&path("backup"), tenant)?;
        let raw: String = custody
            .0
            .query_row("SELECT archive FROM cutovers", [], |r| r.get(0))?;
        let set = |c: &Custody, data: &str| c.0.execute("UPDATE cutovers SET archive=?1", [data]);
        let mut bad: Archive = serde_json::from_str(&raw)?;
        bad.evidence = periodic;
        set(&custody, &serde_json::to_string(&bad)?)?;
        assert!(recover(&mut custody, &live).is_err());
        held(&path("backup"), tenant)?;
        let mut bad: Archive = serde_json::from_str(&raw)?;
        bad.image.tables.remove("balances");
        set(&custody, &serde_json::to_string(&bad)?)?;
        assert!(recover(&mut custody, &live).is_err());
        held(&path("backup"), tenant)?;
        set(&custody, &raw)?;
        assert!(recover(&mut custody, &a).is_err(), "stale directory");
        held(&path("backup"), tenant)?;
        backup(&custody.0, &path("copied-seal"))?;
        let generation = recover(&mut custody, &live)?;
        assert_eq!(
            generation,
            inventory.snapshot(tenant, &a.account)?.generation
        );
        Journal::open(&path("backup"))?.write(tenant, 21, |s| {
            assert!(!s.locked && s.generation == generation && generation > 1);
            let p = proposal("op41", 3)?;
            let mut op = s.propose("retry", ANA, p.clone(), ATTEMPT)?;
            assert_eq!(op.id, "op41");
            assert_eq!(op.status, "completed");
            assert!(s.receipt(&mut op, &receipt)?);
            assert!(!s.claim(&mut op, &p, ATTEMPT, Gate::Immediate)?);
            assert_eq!(
                s.balance("op41")?,
                json!({"claims":1,"heldMicros":0,"spentMicros":42,
                "heldUnits":0,"settledUnits":3})
            );
            assert_eq!(s.a.owners[SUPPORT], "user/ren");
            assert_eq!(s.children()?.0, 1);
            assert_eq!(
                s.plan("next", ANA, proposal("next", 1)?, ATTEMPT)?.status,
                "denied"
            );
            let audit = s.export_evidence(&key)?;
            audit.verify(tenant, &public)?;
            for kind in ["issued", "settled", "recoverySeal", "recovered"] {
                assert_eq!(audit.events.iter().filter(|e| e["kind"] == kind).count(), 1);
            }
            Ok(())
        })?;
        assert_eq!(inventory.counts(tenant, &a.account)?, (1, 0));
        // Independent custody is single-use even with a second copy.
        let mut duplicate = Journal::open(&path("duplicate"))?;
        for store in ["custody", "copied-seal"] {
            assert!(
                Custody::open(&path(store))?
                    .recover(&mut duplicate, tenant, 22, &inventory, &public, &live)
                    .is_err()
            );
            held(&path("duplicate"), tenant)?;
        }

        // A later full actor revocation is also a valid authority state.
        // Restore the same old backup only after a new, independently
        // fenced cutover. The original effect and charge are still final.
        let revoked = target.write(tenant, 23, |s| {
            s.a.suspended = true;
            s.a.owner_revision += 1;
            s.a.revision_of_grants += 1;
            Ok(s.a.clone())
        })?;
        custody.seal(&mut target, tenant, 24, &inventory, &key)?;
        let next = custody.recover(&mut duplicate, tenant, 25, &inventory, &public, &revoked)?;
        assert!(next > generation);
        duplicate.write(tenant, 26, |s| {
            assert!(s.a.suspended);
            assert_eq!(
                s.plan("next", ANA, proposal("next", 1)?, ATTEMPT)?.status,
                "suspended"
            );
            assert_eq!(s.balance("op41")?["spentMicros"], 42);
            Ok(())
        })
    }

    #[test]
    fn missing_final_or_lost_hold_cannot_revive_an_unsent_claim() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = |name| dir.path().join(name);
        let a = fixture()?;
        let tenant = &a.tenant;
        let mut journal = Journal::open(&path("source"))?;
        journal.enroll(&a)?;
        backup(&journal.db, &path("backup"))?;
        let inventory = Inventory::open(&path("inventory"))?;
        let unsent = issue(&mut journal, tenant, "op41", 3)?;
        let key = signer();
        let mut restored = Journal::open(&path("backup"))?;
        let mut custody = Custody::open(&path("custody"))?;
        let mut attempt = |custody: &mut Custody| {
            custody.recover(
                &mut restored,
                tenant,
                20,
                &inventory,
                &key.verifying_key(),
                &a,
            )
        };
        assert!(attempt(&mut custody).is_err());
        held(&path("backup"), tenant)?;
        assert!(inventory.deliver(&unsent).is_err());

        // Even a signed image cannot overrule an audited outstanding claim.
        journal
            .db
            .execute("DELETE FROM balances WHERE tenant=?1", [tenant])?;
        custody.seal(&mut journal, tenant, 15, &inventory, &key)?;
        let err = attempt(&mut custody).unwrap_err();
        assert!(format!("{err:#}").contains("ledger history gap"));
        held(&path("backup"), tenant)
    }

    #[test]
    fn missing_inventory_page_rolls_back_import_then_reconciles_without_sending() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = |name| dir.path().join(name);
        let mut a = fixture()?;
        a.budget = 300;
        let tenant = &a.tenant;
        let mut journal = Journal::open(&path("source"))?;
        journal.enroll(&a)?;
        backup(&journal.db, &path("backup"))?;
        let inventory = Inventory::open(&path("inventory"))?;
        inventory.deliver(&issue(&mut journal, tenant, "op41", 1)?)?;
        inventory.close(&issue(&mut journal, tenant, "op42", 1)?)?;
        let unsent = issue(&mut journal, tenant, "op43", 1)?;
        let reviewed = proposal("pre-approved", 1)?;
        journal.write(tenant, 12, |s| {
            let mut op = s.propose("op44", ANA, reviewed.clone(), ATTEMPT)?;
            let digest = op.digest.clone();
            assert!(s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?);
            Ok(())
        })?;
        let key = signer();
        let mut custody = Custody::open(&path("custody"))?;
        custody.seal(&mut journal, tenant, 15, &inventory, &key)?;
        assert!(inventory.deliver(&unsent).is_err());

        // The retained end hash still matches. Only listing the real pages
        // detects the missing first record before the zero marker.
        backup(&Connection::open(path("inventory"))?, &path("gap"))?;
        Connection::open(path("gap"))?.execute("DELETE FROM reservations WHERE position=1", [])?;
        let gap = Inventory::open(&path("gap"))?;
        assert_eq!(
            gap.snapshot(tenant, &a.account)?,
            inventory.snapshot(tenant, &a.account)?
        );
        let mut restored = Journal::open(&path("backup"))?;
        assert!(
            custody
                .recover(&mut restored, tenant, 20, &gap, &key.verifying_key(), &a)
                .is_err()
        );
        held(&path("backup"), tenant)?;
        let rolled_back = Inventory::open(&path("rolled-back"))?;
        assert!(
            custody
                .recover(
                    &mut restored,
                    tenant,
                    20,
                    &rolled_back,
                    &key.verifying_key(),
                    &a
                )
                .is_err()
        );
        held(&path("backup"), tenant)?;

        custody.recover(
            &mut restored,
            tenant,
            21,
            &inventory,
            &key.verifying_key(),
            &a,
        )?;
        restored.write(tenant, 22, |s| {
            assert!(!s.claim(&mut s.get("op44")?, &reviewed, ATTEMPT, Gate::Immediate)?);
            assert_eq!(s.get("op44")?.status, "unavailable");
            assert_eq!(s.get("op41")?.status, "completed");
            assert_eq!(s.balance("op41")?["spentMicros"], 42);
            assert_eq!(s.get("op42")?.status, "closed");
            assert_eq!(
                s.balance("op42")?,
                json!({"claims":1,"heldMicros":0,"spentMicros":0,
                "heldUnits":0,"settledUnits":0})
            );
            let mut unknown = s.get("op43")?;
            assert_eq!(unknown.status, "unknown");
            assert_eq!(
                s.balance("op43")?,
                json!({"claims":1,"heldMicros":100,"spentMicros":0,
                "heldUnits":1,"settledUnits":0})
            );
            assert!(!s.claim(
                &mut unknown,
                &proposal("op43", 1)?,
                ATTEMPT,
                Gate::Immediate
            )?);
            Ok(())
        })?;
        assert_eq!(inventory.counts(tenant, &a.account)?, (1, 1));
        Ok(())
    }
}
