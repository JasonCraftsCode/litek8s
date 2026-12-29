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
            let history: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM audit WHERE tenant=?1)",
                [&a.tenant],
                |r| r.get(0),
            )?;
            ensure!(!history, "orphaned retirement enrollment");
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

use ed25519_dalek::Signature;
use rusqlite::OpenFlags;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf};

const DOMAIN: &str = "litek8s/actors/retire-sqlite-tenant/v1";
const VALIDITY_SECONDS: i64 = 300;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    tenant: String,
    enrollment_id: String,
    generation: i64,
    facts_digest: String,
    audit_position: usize,
    audit_head: String,
    rows: BTreeMap<String, usize>,
    rows_digest: String,
    issued_at: i64,
    expires_at: i64,
}

impl Request {
    fn message(&self) -> Result<String> {
        Ok(String::from_utf8(serde_jcs::to_vec(&(DOMAIN, self))?)?)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    request: Request,
    signature: String,
}

impl Authorization {
    fn verify(&self, tenant: &str, pin: &Value, at: i64) -> Result<()> {
        let r = &self.request;
        ensure!(
            r.tenant == tenant
                && r.enrollment_id == pin["enrollmentId"]
                && r.generation > 0
                && r.issued_at > 0
                && r.issued_at.checked_add(VALIDITY_SECONDS) == Some(r.expires_at)
                && (r.issued_at..r.expires_at).contains(&at),
            "wrong retirement scope or expired authorization"
        );
        let mut public = [0; 32];
        hex::decode_to_slice(
            pin["publicKey"]
                .as_str()
                .context("missing retirement pin")?,
            &mut public,
        )?;
        let key = VerifyingKey::from_bytes(&public)?;
        ensure!(!key.is_weak(), "weak retirement key");
        let signature = Signature::from_slice(&hex::decode(&self.signature)?)?;
        key.verify_strict(r.message()?.as_bytes(), &signature)
            .context("invalid retirement signature")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Tombstone {
    authorization: Authorization,
    retired_at: i64,
    final_audit_head: String,
}

// Keep even closed financial history available for reconciliation. The
// offline path never prunes accounting, issued identifiers, or child spend.
fn require_drained(site: &Site<'_>, events: &[Value]) -> Result<()> {
    ensure!(
        !site.locked && site.a.suspended,
        "suspend a live tenant before retirement"
    );
    let tenant = &site.a.tenant;
    let exists =
        |query: &str| -> Result<bool> { Ok(site.db.query_row(query, [tenant], |r| r.get(0))?) };
    ensure!(
        !exists(
            "SELECT EXISTS(SELECT 1 FROM actor_attempts WHERE tenant=?1 AND
          (active<>0 OR json_extract(record,'$.phase') IS NOT 'cleaned'))"
        )?,
        "runner cleanup incomplete"
    );
    ensure!(
        !exists(
            "SELECT EXISTS(SELECT 1 FROM review_runs WHERE tenant=?1 AND json_extract(record,'$.session.pending') IS NOT NULL)"
        )?,
        "unresolved model reservation"
    );
    ensure!(
        !exists(
            "SELECT EXISTS(SELECT 1 FROM children WHERE tenant=?1 AND reserved<>0 AND retired=0)"
        )?,
        "active child reservation"
    );
    ensure!(
        !exists(
            "SELECT EXISTS(SELECT 1 FROM balances WHERE tenant=?1)
         OR EXISTS(SELECT 1 FROM receipts WHERE tenant=?1)
         OR EXISTS(SELECT 1 FROM child_instances WHERE tenant=?1)"
        )? && !events.iter().any(|event| {
            matches!(
                event["kind"].as_str(),
                Some(
                    "issued"
                        | "reserved"
                        | "receipt"
                        | "effectVerified"
                        | "settled"
                        | "childSettled"
                        | "quarantined"
                )
            ) || !event["evidence"]["childAccounting"].is_null()
        }),
        "financial history requires continued custody"
    );
    ensure!(
        !exists(
            "SELECT EXISTS(SELECT 1 FROM operations WHERE tenant=?1 AND
            (state NOT IN ('cancelled','refused','denied')
             OR json_extract(data,'$.status') IS NOT state
             OR json_extract(data,'$.quarantined') IS NOT 0
             OR json_extract(data,'$.witness') IS NOT NULL))"
        )?,
        "unresolved operation"
    );
    recovery::check_state(site, events)
}

// Bind the signature to every tenant row, including mutable state that does
// not advance the essential event cursor (e.g. a cleaned Job or replay nonce).
fn request(site: &Site<'_>, issued_at: i64) -> Result<Request> {
    let tenant = &site.a.tenant;
    let enrolled = pin(site.db, tenant)?.context("no enrolled retirement custodian")?;
    let (events, head) = recovery::read_audit(site.db, tenant)?;
    require_drained(site, &events)?;
    let mut rows = BTreeMap::new();
    let mut hash = Sha256::new();
    for &(table, columns) in recovery::TABLES {
        let sql =
            format!("SELECT json_array({columns}) FROM {table} WHERE tenant=?1 ORDER BY rowid");
        let mut stmt = site.db.prepare(&sql)?;
        let mut count = 0;
        for row in stmt.query_map([tenant], |r| r.get::<_, String>(0))? {
            hash.update(serde_jcs::to_vec(&(table, row?))?);
            count += 1;
        }
        rows.insert(table.to_owned(), count);
    }
    Ok(Request {
        tenant: tenant.clone(),
        enrollment_id: enrolled["enrollmentId"]
            .as_str()
            .context("missing enrollment id")?
            .into(),
        generation: site.generation,
        facts_digest: digest(&site.a)?,
        audit_position: events.len(),
        audit_head: head,
        rows,
        rows_digest: hex::encode(hash.finalize()),
        issued_at,
        expires_at: issued_at
            .checked_add(VALIDITY_SECONDS)
            .context("invalid retirement time")?,
    })
}

// A snapshot may set locked=1 on every tenant, including a retired one.
// Forbid any change to the tombstone, resurrection or new audit suffix.
const SEAL: &str = "
CREATE TRIGGER IF NOT EXISTS retired_site_immutable BEFORE UPDATE ON sites
WHEN json_type(OLD.facts,'$.retirement') IS NOT NULL AND
 (NEW.tenant<>OLD.tenant OR NEW.generation<>OLD.generation OR NEW.facts<>OLD.facts OR NEW.locked<>1)
BEGIN SELECT RAISE(ABORT,'tenant permanently retired'); END;
CREATE TRIGGER IF NOT EXISTS retired_site_retain BEFORE DELETE ON sites
WHEN json_type(OLD.facts,'$.retirement') IS NOT NULL
BEGIN SELECT RAISE(ABORT,'tenant permanently retired'); END;
CREATE TRIGGER IF NOT EXISTS retired_site_reuse BEFORE INSERT ON sites
WHEN EXISTS(SELECT 1 FROM sites WHERE tenant=NEW.tenant AND locked=1 AND json_type(facts,'$.retirement') IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'tenant permanently retired'); END;
CREATE TRIGGER IF NOT EXISTS retired_site_audit BEFORE INSERT ON audit
WHEN EXISTS(SELECT 1 FROM sites WHERE tenant=NEW.tenant AND locked=1 AND json_type(facts,'$.retirement') IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'tenant permanently retired'); END;";

fn apply(site: &Site<'_>, authorization: Authorization) -> Result<()> {
    let tenant = &site.a.tenant;
    let enrolled = pin(site.db, tenant)?.context("no enrolled retirement custodian")?;
    authorization.verify(tenant, &enrolled, site.now)?;
    let r = &authorization.request;
    ensure!(
        *r == request(site, r.issued_at)?,
        "tenant changed since retirement plan"
    );
    let generation = site
        .generation
        .checked_add(1)
        .context("generation exhausted")?;
    site.event(
        "tenantRetired",
        json!({"generation":generation,"authorizationDigest":digest(&authorization)?}),
    )?;
    let (_, head) = recovery::read_audit(site.db, tenant)?;
    for &(table, _) in recovery::TABLES {
        if matches!(table, "balances" | "receipts" | "child_instances") {
            ensure!(r.rows[table] == 0, "accounting history cannot be removed");
            continue;
        }
        let count = site
            .db
            .execute(&format!("DELETE FROM {table} WHERE tenant=?1"), [tenant])?;
        ensure!(count == r.rows[table], "unexpected retirement row count");
    }
    let tombstone = Tombstone {
        authorization,
        retired_at: site.now,
        final_audit_head: head,
    };
    let raw = serde_json::to_string(&json!({"retirement": tombstone}))?;
    ensure!(raw.starts_with(MARKER), "invalid tombstone encoding");
    site.db.execute_batch(SEAL)?;
    let updated = site.db.execute(
        "UPDATE sites SET facts=?2, generation=?3, locked=1 WHERE tenant=?1 AND generation=?4 AND locked=0",
        params![tenant,raw,generation,site.generation],
    )?;
    ensure!(updated == 1, "lost retirement lock");
    Ok(())
}

fn report(db: &Connection, tenant: &str) -> Result<Value> {
    let (raw, generation, locked): (String, i64, bool) = db.query_row(
        "SELECT facts,generation,locked FROM sites WHERE tenant=?1",
        [tenant],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let enrolled = pin(db, tenant)?;
    if !raw.starts_with(MARKER) {
        let facts: Authority = serde_json::from_str(&raw)?;
        ensure!(facts.tenant == tenant, "tenant mismatch");
        return Ok(
            json!({"tenant":tenant, "retired":false, "configured":enrolled.is_some(),
            "suspended":facts.suspended, "locked":locked, "generation":generation}),
        );
    }
    let tombstone: Tombstone =
        serde_json::from_value(crate::api::parse_object(raw.as_bytes())?["retirement"].take())?;
    let auth = &tombstone.authorization;
    auth.verify(
        tenant,
        &enrolled.context("missing retirement pin")?,
        tombstone.retired_at,
    )?;
    let (events, head) = recovery::read_audit(db, tenant)?;
    let last = events.last().context("missing retirement evidence")?;
    ensure!(
        locked
            && auth.request.generation.checked_add(1) == Some(generation)
            && auth.request.audit_position.checked_add(1) == Some(events.len())
            && tombstone.final_audit_head == head
            && last["kind"] == "tenantRetired"
            && last["at"] == tombstone.retired_at
            && last["previous"] == auth.request.audit_head
            && last["evidence"]["generation"] == generation
            && last["evidence"]["authorizationDigest"] == digest(auth)?,
        "invalid retirement evidence"
    );
    for &(table, _) in recovery::TABLES {
        let remaining: bool = db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE tenant=?1)"),
            [tenant],
            |r| r.get(0),
        )?;
        ensure!(!remaining, "residual tenant rows in {table}");
    }
    Ok(
        json!({"tenant":tenant,"retired":true,"generation":generation,"retiredAt":tombstone.retired_at,
        "retainedAudit":{"position":events.len(),"head":head},"removedRows":auth.request.rows,
        "reuseAllowed":false,"physicalErasureVerified":false,
        "pendingCustody":["enrollmentAndCertificates","providersAndRoutes","captureVaultAndKeys",
            "independentAuditAndBilling","backupsAndReplicas","sqlitePagesAndWal"]}),
    )
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// Produce the five-minute request for the already enrolled custodian.
    Plan {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        tenant: String,
    },
    /// Verify the signed request and permanently retire one drained tenant.
    Apply {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        authorization: PathBuf,
    },
    /// Check the retained evidence and report outstanding custody work.
    Status {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        tenant: String,
    },
}

fn input(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).context("missing retirement input")?;
    ensure!(m.is_file() && m.len() > 0, "invalid retirement input");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1, "hard-linked retirement input");
    }
    Ok(())
}

fn inspect(db: &Connection) -> Result<()> {
    ensure!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 2,
        "unsupported journal schema"
    );
    recovery::check_schema(db)?;
    // Never execute extension-specific cleanup triggers on an operator's
    // behalf. A custom trigger might modify an unrelated tenant.
    let unknown_trigger: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name NOT IN
         ('immutable_event','retain_event','attempt_created','attempt_changed',
          'retired_site_immutable','retired_site_retain','retired_site_reuse','retired_site_audit'))",
        [], |r|r.get(0),
    )?;
    ensure!(!unknown_trigger, "unexpected journal trigger");
    // An unrecognized table may contain tenant records or outstanding charges.
    let mut stmt = db.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'",
    )?;
    for table in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let name = table?;
        ensure!(
            matches!(name.as_str(), "sites" | "audit")
                || recovery::TABLES.iter().any(|(t, _)| *t == name),
            "retirement requires a dedicated, recognized actor journal"
        );
    }
    Ok(())
}

impl Action {
    pub fn run(self) -> Result<Value> {
        let (path, tenant) = match &self {
            Self::Plan { journal, tenant }
            | Self::Apply {
                journal, tenant, ..
            }
            | Self::Status { journal, tenant } => (journal, tenant),
        };
        input(path)?;
        let authorization = if let Self::Apply { authorization, .. } = &self {
            use std::io::Read;
            input(authorization)?;
            ensure!(
                path.canonicalize()? != authorization.canonicalize()?,
                "aliased retirement input"
            );
            let mut buf = Vec::new();
            fs::File::open(authorization)?
                .take(16385)
                .read_to_end(&mut buf)?;
            ensure!(buf.len() <= 16384, "oversized retirement authorization");
            Some(serde_json::from_value::<Authorization>(
                crate::api::parse_object(&buf)?,
            )?)
        } else {
            None
        };
        let flags = if authorization.is_some() {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        // Resolve system path aliases such as /var on macOS, while keeping
        // the final journal component under SQLite's no-follow check.
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let source = parent
            .canonicalize()?
            .join(path.file_name().context("missing journal name")?);
        let mut db = Connection::open_with_flags(source, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        let behavior = if authorization.is_some() {
            db.execute_batch("PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;")?;
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = db.transaction_with_behavior(behavior)?;
        inspect(&tx)?;
        if matches!(self, Self::Status { .. }) {
            return report(&tx, tenant);
        }
        let (raw, generation, locked): (String, i64, bool) = tx
            .query_row(
                "SELECT facts,generation,locked FROM sites WHERE tenant=?1",
                [tenant],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .context("missing tenant")?;
        require_active(&raw)?;
        let a: Authority = serde_json::from_str(&raw)?;
        ensure!(
            a.tenant == *tenant && a.account == format!("inventory/{tenant}"),
            "tenant mismatch"
        );
        let now = i64::try_from(crate::identity::now()?)?;
        let site = Site {
            db: &tx,
            a,
            now,
            generation,
            locked,
            vault: None,
            activated: None,
        };
        if let Some(authorization) = authorization {
            let expires_at = authorization.request.expires_at;
            apply(&site, authorization)?;
            let result = report(&tx, tenant)?;
            ensure!(
                i64::try_from(crate::identity::now()?)? < expires_at,
                "retirement authorization expired"
            );
            tx.commit()?;
            Ok(result)
        } else {
            let request = request(&site, now)?;
            Ok(json!({"request":request, "signingInput":request.message()?}))
        }
    }
}
