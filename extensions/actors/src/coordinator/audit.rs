//! The coordinator can request a reservation acknowledgment. Only the
//! separately authenticated auditor can return one. Acknowledging never
//! issues work and does not relax an attempt or approval check.
use super::*;
use crate::store::Gate;
use ed25519_dalek::{Signature, VerifyingKey};

/// Run only while optional evidence or independent holds are enabled.
/// Journal::write also runs retention on each request, including reads.
pub(super) async fn maintain(coordinator: std::sync::Arc<Coordinator>) -> Result<()> {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let service = coordinator.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            let mut db = service
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("audit journal unavailable"))?;
            db.write(&service.cfg.tenant, i64::try_from(identity::now()?)?, |s| {
                if !s.locked && service.cfg.audit_key.is_some() {
                    sweep(s)?;
                }
                Ok(())
            })
        })
        .await?;
        if result.is_err() {
            eprintln!("actor evidence maintenance unavailable");
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Capture {
    database: PathBuf,
    encryption_key: PathBuf,
    pub policy: crate::store::capture::Policy,
}
impl Capture {
    pub fn validate(&mut self, base: &Path, journal: &Path, tenant: &str) -> Result<()> {
        self.policy.validate(tenant)?;
        self.encryption_key = base.join(&self.encryption_key);
        self.database = base.join(&self.database);
        let path = |p: &Path| -> Result<PathBuf> {
            if p.exists() {
                return Ok(p.canonicalize()?);
            }
            Ok(p.parent()
                .context("database directory")?
                .canonicalize()?
                .join(p.file_name().context("database name")?))
        };
        ensure!(
            path(&self.database)? != path(journal)?
                && path(&self.database)? != path(&self.encryption_key)?,
            "capture requires a separate database and key"
        );
        let mut key = [0; 32];
        hex::decode_to_slice(
            std::fs::read_to_string(&self.encryption_key)?.trim(),
            &mut key,
        )?;
        Ok(())
    }
    pub fn open(&self, tenant: &str) -> Result<crate::store::capture::Vault> {
        crate::store::capture::Vault::open(
            &self.database,
            &self.encryption_key,
            tenant,
            self.policy.clone(),
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledgment {
    reservation: String,
    signature: String,
}

pub(super) fn enroll(s: &Site<'_>, key: Option<&VerifyingKey>) -> Result<()> {
    let pin = key.map(|key| hex::encode(key.as_bytes()));
    let old: Option<String> =
        s.db.query_row(
            "SELECT json_extract(payload,'$.evidence.publicKey') FROM audit
         WHERE tenant=?1 AND json_extract(payload,'$.kind')='witnessEnrolled' LIMIT 1",
            [&s.a.tenant],
            |r| r.get(0),
        )
        .optional()?;
    if old.is_some() {
        ensure!(
            old == pin,
            "independent audit pin cannot be removed or replaced on restart"
        );
    } else if let Some(public_key) = pin {
        s.event("witnessEnrolled", json!({"publicKey":public_key}))?;
    }
    Ok(())
}

pub(super) fn sweep(s: &Site<'_>) -> Result<()> {
    // A missing witness must never hold a budget beyond the review deadline.
    // Limit cleanup work per transaction. Issued rows are never released here.
    let ids =
        s.db.prepare(
            "SELECT id FROM operations WHERE tenant=?1 AND state='reserved'
        AND (json_extract(data,'$.expiry')<=?2 OR json_extract(data,'$.vote.expires')<=?2)
        LIMIT 64",
        )?
        .query_map(params![s.a.tenant, s.now], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        let mut o = s.get(&id)?;
        ensure!(
            o.witness.is_some() && s.balance(&id)?["claims"] == 0,
            "invalid reservation"
        );
        s.cancel(&mut o)?;
    }
    Ok(())
}

pub(super) fn acknowledge(
    s: &Site<'_>,
    key: &VerifyingKey,
    id: &str,
    body: Value,
) -> Result<Reply> {
    let ack: Acknowledgment = parse(body)?;
    let mut o = s.get(id)?;
    if s.locked
        || o.generation != s.generation
        || o.cancelled
        || o.status != "reserved"
        || o.witness.as_ref() != Some(&ack.reservation)
        || !o.valid_review(&s.a, s.now)
    {
        return Ok(conflict());
    }
    let mut raw = [0; 64];
    if hex::decode_to_slice(&ack.signature, &mut raw).is_err()
        || key
            .verify_strict(ack.reservation.as_bytes(), &Signature::from_bytes(&raw))
            .is_err()
    {
        return Ok(denied());
    }
    if o.acknowledgment.is_none() {
        o.acknowledgment = Some(ack.signature);
        s.save(&o, "acknowledged")?;
    }
    Ok((
        200,
        json!({"operationId":id,"reservation":ack.reservation,"acknowledged":true}),
    ))
}

pub(super) fn prepare(s: &Site<'_>, key: &VerifyingKey, mut o: Operation) -> Result<Reply> {
    if o.status == "approved" {
        let p = o.proposal.clone();
        let attempt = o.attempt.clone();
        ensure!(
            !s.claim(&mut o, &p, &attempt, Gate::Reserve(key))?,
            "reservation issued"
        );
    }
    if o.status == "reserved" {
        // The worker can poll the proposal. Only a later, authenticated
        // continuation can consume an already committed acknowledgment.
        o.status = if o.acknowledgment.is_some() {
            "approved"
        } else {
            "pending"
        }
        .into();
    }
    Ok(result(&o, false))
}

pub(super) fn issue(
    s: &Site<'_>,
    key: Option<&VerifyingKey>,
    o: &mut Operation,
    p: &Proposal,
    attempt: &str,
) -> Result<bool> {
    let Some(key) = key else {
        return s.claim(o, p, attempt, Gate::Immediate);
    };
    let Some(raw) = o.acknowledgment.as_ref() else {
        return Ok(false);
    };
    let signature = Signature::from_slice(&hex::decode(raw)?)?;
    s.claim(o, p, attempt, Gate::Acknowledge(key, &signature))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn witness_cannot_bypass_review_expiry_or_issue_a_second_claim() -> Result<()> {
        let f = &verify_cases(CASES)?["fixture"];
        let p = crate::rehearsal::proposal(f)?;
        let signing = SigningKey::from_bytes(&[37; 32]);
        let key = signing.verifying_key();
        for expire in [true, false] {
            let root = tempfile::tempdir()?;
            let path = root.path().join("journal");
            let mut db = Journal::open(&path)?;
            db.enroll(&Authority::fixture(f, Engine::Cel)?)?;
            let ack=db.write("shop-8",100,|s|{
                enroll(s,Some(&key))?;
                let mut o=s.propose("op","user/ana",p.clone(),"job")?;
                assert_eq!(prepare(s,&key,o.clone())?.1["status"],"pending");
                assert_eq!(s.balance("op")?["heldUnits"],0);
                let pin=o.digest.clone();
                assert!(s.decide(&mut o,"user/lee",1,&pin,"approve",true)?);
                assert_eq!(prepare(s,&key,o)?.1["status"],"pending");
                let mut o=s.get("op")?;
                assert_eq!(s.balance("op")?["heldUnits"],3);
                assert!(!issue(s,Some(&key),&mut o,&p,"job")?);
                let reservation=o.witness.unwrap();
                Ok(json!({"reservation":reservation,"signature":hex::encode(signing.sign(reservation.as_bytes()).to_bytes())}))
            })?;
            drop(db);
            let mut db = Journal::open(&path)?;
            assert!(db.write("shop-8", 101, |s| enroll(s, None)).is_err());
            db.write("shop-8", if expire { 420 } else { 101 }, |s| {
                enroll(s, Some(&key))?;
                sweep(s)?;
                if expire {
                    assert_eq!(acknowledge(s, &key, "op", ack)?.0, 409);
                    assert_eq!(s.balance("op")?["heldMicros"], 0);
                    assert_eq!(s.balance("op")?["claims"], 0);
                } else {
                    let mut fake = ack.clone();
                    fake["signature"] = json!("00".repeat(64));
                    assert_eq!(acknowledge(s, &key, "op", fake)?.0, 403);
                    assert_eq!(acknowledge(s, &key, "op", ack.clone())?.0, 200);
                    assert_eq!(acknowledge(s, &key, "op", ack)?.0, 200);
                    assert_eq!(s.balance("op")?["claims"], 0);
                    let mut o = s.get("op")?;
                    assert_eq!(prepare(s, &key, o.clone())?.1["status"], "approved");
                    assert!(issue(s, Some(&key), &mut o, &p, "job")?);
                    assert!(!issue(s, Some(&key), &mut o, &p, "job")?);
                    assert_eq!(s.balance("op")?["claims"], 1);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
