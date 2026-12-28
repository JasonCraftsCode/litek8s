//! Independent, single-tenant evidence mirror. Commit the entire page,
//! signed checkpoint and outbound requests before sending any acknowledgment.
use crate::{
    api::{parse_object, valid_id},
    connector::https::{Endpoint, Peer},
    contract::digest,
    domain::SUPPORT,
    store::{
        Vote,
        recovery::{Checkpoint, Evidence},
    },
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    tenant: String,
    coordinator: Endpoint,
    database: PathBuf,
    signing_key: PathBuf,
}
struct Mirror {
    tenant: String,
    db: Connection,
    signing: SigningKey,
}

// Check what the archive can establish from the immutable reservation.
// Live membership and alias resolution remain coordinator responsibilities.
fn check_reviews(event: &Value, intent: &str) -> Result<()> {
    let v = &event["evidence"];
    let authority = &v["authority"];
    let quorum = match authority.get("reviewQuorum") {
        None => 1,
        Some(n) => n
            .as_u64()
            .filter(|n| (1..=16).contains(n))
            .context("invalid review quorum")?,
    };
    let mut votes: Vec<Vote> = v
        .get("priorReviews")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    votes.push(serde_json::from_value(v["review"].clone())?);
    ensure!(votes.len() as u64 == quorum, "incomplete review quorum");
    let at = event["at"].as_i64().context("missing reservation time")?;
    let subject = v["subject"].as_str().context("missing subject")?;
    let mut people = BTreeSet::new();
    for vote in votes {
        ensure!(
            vote.digest == intent
                && vote.expires > at
                && v["expires"] == vote.expires
                && !vote.human.is_empty()
                && people.insert(vote.human.clone()),
            "invalid or duplicate review"
        );
        if vote.confirmation {
            ensure!(
                quorum == 1
                    && authority["governance"] == "personal"
                    && authority["independent"] == false
                    && authority["owners"][SUPPORT] == vote.human,
                "invalid owner confirmation"
            );
        } else {
            ensure!(vote.human != subject, "self review");
        }
    }
    Ok(())
}

impl Mirror {
    fn open(path: &Path, tenant: String, signing: SigningKey) -> Result<Self> {
        ensure!(valid_id(&tenant), "invalid tenant");
        let db = Connection::open(path)?;
        db.execute_batch("
        PRAGMA journal_mode=WAL;
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS pages(position INTEGER PRIMARY KEY, checkpoint TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS events(position INTEGER PRIMARY KEY, event TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS deliveries(reservation TEXT PRIMARY KEY, operation TEXT NOT NULL,
          signature TEXT NOT NULL, outcome INTEGER) STRICT;")?;
        Ok(Self {
            tenant,
            db,
            signing,
        })
    }
    fn last(&self) -> Result<Option<Checkpoint>> {
        let raw: Option<String> = self
            .db
            .query_row(
                "SELECT checkpoint FROM pages ORDER BY position DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        let cp: Checkpoint = serde_json::from_str(&raw)?;
        ensure!(cp.tenant == self.tenant, "foreign witness database");
        let sig = Signature::from_slice(&hex::decode(&cp.signature)?)?;
        self.signing
            .verifying_key()
            .verify_strict(&cp.message()?, &sig)?;
        let (n, last): (i64, i64) = self.db.query_row(
            "SELECT count(*),coalesce(max(position),0) FROM events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            n == last && u64::try_from(n)? == cp.position,
            "incomplete witness history"
        );
        Ok(Some(cp))
    }

    fn append(&mut self, page: &Value) -> Result<Checkpoint> {
        let generation = page["generation"]
            .as_i64()
            .filter(|g| *g > 0)
            .context("missing generation")?;
        let mut cp = self.last()?.unwrap_or_else(|| Checkpoint {
            tenant: self.tenant.clone(),
            generation,
            position: 0,
            digest: String::new(),
            signature: String::new(),
        });
        ensure!(generation >= cp.generation, "writer generation regressed");
        let entries = page["items"]
            .as_array()
            .filter(|a| a.len() <= 256)
            .context("invalid page")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for entry in entries {
            let e = &entry["event"];
            cp.position = cp.position.checked_add(1).context("position overflow")?;
            ensure!(
                e["tenant"] == self.tenant
                    && e["previous"] == cp.digest
                    && e["position"] == cp.position,
                "audit page fork or gap"
            );
            cp.digest = digest(e)?;
            ensure!(entry["digest"] == cp.digest, "altered audit event");
            tx.execute(
                "INSERT INTO events VALUES(?1,?2)",
                params![i64::try_from(cp.position)?, e.to_string()],
            )?;
            if e["kind"] == "witnessEnrolled" {
                ensure!(
                    e["evidence"]["publicKey"]
                        == hex::encode(self.signing.verifying_key().as_bytes()),
                    "wrong signing authority"
                );
            }
            if e["kind"] != "reserved" {
                continue;
            }
            let v = &e["evidence"];
            // A recovery can carry older reservations. Never authorize one
            // from a previous generation, or accept an arbitrary signing input.
            if v["generation"] != generation {
                continue;
            }
            let op = v["operation"]
                .as_str()
                .filter(|id| valid_id(id))
                .context("operation ID")?;
            let intent = v["digest"].as_str().context("missing intent")?;
            let rev = v["revision"].as_u64().context("missing revision")?;
            check_reviews(e, intent)?;
            let reservation = digest(&(
                "reserve",
                intent,
                rev,
                self.signing.verifying_key().to_bytes(),
            ))?;
            ensure!(
                v["reservation"] == reservation
                    && v["status"] == "reserved"
                    && v["balances"]["claims"] == 0
                    && v["balances"]["heldUnits"].as_u64().is_some_and(|n| n > 0)
                    && v["balances"]["heldMicros"].as_u64().is_some_and(|n| n > 0),
                "reservation evidence mismatch"
            );
            let sig = hex::encode(self.signing.sign(reservation.as_bytes()).to_bytes());
            tx.execute(
                "INSERT INTO deliveries VALUES(?1,?2,?3,NULL)",
                params![reservation, op, sig],
            )?;
        }
        ensure!(
            page["cursor"] == cp.position && page["head"] == cp.digest,
            "truncated or divergent page"
        );
        cp.generation = generation;
        cp.signature = hex::encode(self.signing.sign(&cp.message()?).to_bytes());
        tx.execute("INSERT INTO pages VALUES(?1,?2) ON CONFLICT(position) DO UPDATE SET checkpoint=excluded.checkpoint",params![i64::try_from(cp.position)?,serde_json::to_string(&cp)?])?;
        tx.commit()?;
        Ok(cp)
    }
    fn export(&self) -> Result<Evidence> {
        let checkpoint = self.last()?.context("no signed checkpoint")?;
        let mut stmt = self
            .db
            .prepare("SELECT event FROM events ORDER BY position")?;
        let events = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(parse_object(r?.as_bytes())?))
            .collect::<Result<Vec<_>>>()?;
        let evidence = Evidence { checkpoint, events };
        evidence.verify(&self.tenant, &self.signing.verifying_key())?;
        Ok(evidence)
    }
    async fn deliver(&self, peer: &Peer) -> Result<(usize, usize)> {
        let pending=self.db.prepare("SELECT reservation,operation,signature FROM deliveries WHERE outcome IS NULL ORDER BY rowid LIMIT 256")?
         .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let (mut accepted, mut stale) = (0, 0);
        for (reservation, op, signature) in pending {
            ensure!(valid_id(&op), "invalid operation");
            let path = format!("/v1alpha1/operations/{op}/acknowledge");
            let (code, reply) = peer
                .post(
                    &path,
                    &json!({"reservation":reservation,"signature":signature}),
                )
                .await?;
            match code {
                200 if reply["operationId"] == op
                    && reply["reservation"] == reservation
                    && reply["acknowledged"] == true =>
                {
                    accepted += 1
                }
                409 if reply["reason"] == "conflict" => stale += 1,
                _ => anyhow::bail!("unverified acknowledgment response"),
            }
            self.db.execute(
                "UPDATE deliveries SET outcome=?2 WHERE reservation=?1",
                params![reservation, code],
            )?;
        }
        Ok((accepted, stale))
    }
}

fn read_key(path: &Path) -> Result<SigningKey> {
    let mut seed = [0; 32];
    hex::decode_to_slice(fs::read_to_string(path)?.trim(), &mut seed)
        .map_err(|_| anyhow::anyhow!("invalid Ed25519 witness seed"))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Enroll from a restricted file without exposing the seed in process arguments.
pub fn public_key(path: &Path) -> Result<Value> {
    Ok(json!({"publicKey":hex::encode(read_key(path)?.verifying_key().as_bytes())}))
}

/// Run one bounded collection cycle, or verify and export the local snapshot.
/// A failed call may leave committed requests. The next call retries only
/// the evidence delivery and cannot call an inventory endpoint.
pub async fn run(config: &Path, export: bool) -> Result<Value> {
    let cfg: Settings = serde_json::from_value(parse_object(&fs::read(config)?)?)?;
    let base = config.parent().context("configuration directory")?;
    let mut mirror = Mirror::open(
        &base.join(cfg.database),
        cfg.tenant,
        read_key(&base.join(cfg.signing_key))?,
    )?;
    if export {
        return Ok(json!(mirror.export()?));
    }
    let peer = Peer::open(base, cfg.coordinator)?;
    let after = mirror.last()?.map_or(0, |c| c.position);
    let (status, page) = peer.events(after).await?;
    ensure!(status == 200, "audit feed unavailable ({status})");
    let cp = mirror.append(&page)?;
    let (accepted, stale) = mirror.deliver(&peer).await?;
    Ok(json!({"checkpoint":cp,"collected":cp.position-after,"acknowledged":accepted,"stale":stale}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unproven_quorum_cannot_advance_the_checkpoint_or_enqueue_a_signature() -> Result<()> {
        let signing = SigningKey::from_bytes(&[42; 32]);
        let pin = signing.verifying_key().to_bytes();
        let mut mirror = Mirror::open(Path::new(":memory:"), "shop-8".into(), signing)?;
        let vote = |name| json!({"human":name,"digest":"intent","revision":1,"confirmation":false,"expires":15});
        let evidence = json!({
            "authority":{"reviewQuorum":2,"governance":"organizational","independent":true},
            "subject":"user/ana", "operation":"op", "generation":1, "status":"reserved",
            "digest":"intent", "revision":1,"expires":15, "priorReviews":[vote("user/pat")],
            "review":vote("user/lee"), "reservation":digest(&("reserve","intent",1,pin))?,
            "balances":{"claims":0,"heldUnits":1,"heldMicros":1}
        });
        let page = |evidence: &Value| -> Result<Value> {
            let event = json!({"tenant":"shop-8","previous":"","position":1,"kind":"reserved","at":10,"evidence":evidence});
            let head = digest(&event)?;
            Ok(
                json!({"generation":1,"items":[{"event":event,"digest":head}],"cursor":1,"head":head}),
            )
        };
        for (path, bad) in [
            ("/authority/reviewQuorum", json!(0)),
            ("/priorReviews", json!([])),
            ("/priorReviews/0/human", json!("user/lee")),
            ("/priorReviews/0/human", json!("user/ana")),
            ("/priorReviews/0/digest", json!("old")),
            ("/priorReviews/0/expires", json!(10)),
            ("/review/confirmation", json!(true)),
        ] {
            let mut forged = evidence.clone();
            *forged.pointer_mut(path).unwrap() = bad;
            assert!(mirror.append(&page(&forged)?).is_err(), "{path}");
            assert!(mirror.last()?.is_none());
            assert_eq!(
                mirror
                    .db
                    .query_row("SELECT COUNT(*) FROM deliveries", [], |r| r
                        .get::<_, i64>(0))?,
                0
            );
        }
        assert_eq!(mirror.append(&page(&evidence)?)?.position, 1);
        Ok(())
    }
}
