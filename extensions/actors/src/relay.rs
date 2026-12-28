//! Optional, out-of-band delivery of a *projection* of verified witness
//! evidence. A callback is only a wake-up signal. Nothing in a response
//! changes permissions, issues a claim or settles a charge.
use crate::{
    api::{parse_object, valid_id},
    connector::https::{Endpoint, Peer},
    contract::digest,
    store::recovery::Evidence,
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::VerifyingKey;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Channel {
    Inbox,
    Billing,
}
impl Channel {
    fn path(self) -> &'static str {
        match self {
            Self::Inbox => "/v1alpha1/inbox/changed",
            Self::Billing => "/v1alpha1/billing/usage",
        }
    }
    fn project(self, tenant: &str, event: &Value) -> Result<Option<Value>> {
        let e = &event["evidence"];
        let kind = event["kind"].as_str().context("event kind")?;
        let payload = match self {
            // Omit the requester, review decision and even the operation ID.
            // The recipient must fetch its own authorized inbox again.
            Self::Inbox if e["status"] == "pending" && e["operation"].is_string() => {
                json!({"type":"inboxChanged","tenant":tenant})
            }
            Self::Billing if kind == "settled" => {
                let op = e["operation"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .context("billing operation")?;
                let b = &e["balances"];
                ensure!(
                    matches!(e["status"].as_str(), Some("completed" | "closed"))
                        && b["claims"] == 1
                        && b["heldUnits"] == 0
                        && b["heldMicros"] == 0,
                    "unsettled entry"
                );
                let payer = e["payer"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 128)
                    .context("payer")?;
                json!({"type":"inventorySettlement","tenant":tenant,"operationId":op,
                    "payer":payer,"micros":b["spentMicros"].as_u64().context("missing final charge")?,
                    "units":b["settledUnits"].as_u64().context("missing final units")?})
            }
            _ => return Ok(None),
        };
        let id = match self {
            Self::Inbox => digest(&(
                "actors/inbox/v1",
                tenant,
                event["position"].clone(),
                digest(event)?,
            ))?,
            Self::Billing => digest(&("actors/usage/v1", tenant, &payload["operationId"]))?,
        };
        Ok(Some(
            json!({"deliveryId":id,"digest":digest(&payload)?,"payload":payload}),
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Config {
    channel: Channel,
    tenant: String,
    witness_key: String,
    destination: Endpoint,
    database: PathBuf,
}

struct Outbox(Connection);
impl Outbox {
    fn append(&mut self, pin: &str, channel: Channel, history: &Evidence) -> Result<()> {
        let id: i64 = self
            .0
            .query_row("PRAGMA application_id", [], |row| row.get(0))?;
        ensure!(
            id == 0x41435452
                || (id == 0
                    && !self.0.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema)",
                        [],
                        |row| row.get::<_, bool>(0)
                    )?),
            "expected a dedicated relay database"
        );
        self.0.execute_batch("PRAGMA application_id=0x41435452; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS source(singleton INTEGER PRIMARY KEY CHECK(singleton=1),pin TEXT NOT NULL,
            position INTEGER NOT NULL,head TEXT NOT NULL,generation INTEGER NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS pending(id TEXT PRIMARY KEY, hash TEXT NOT NULL, body TEXT, delivered INTEGER NOT NULL) STRICT;")?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cp = &history.checkpoint;
        let source = tx
            .query_row(
                "SELECT pin,position,head,generation FROM source WHERE singleton=1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let start = if let Some((old, n, head, generation)) = source {
            let n = usize::try_from(n)?;
            ensure!(
                old == pin && n <= history.events.len() && generation <= cp.generation,
                "changed destination, trust or history"
            );
            ensure!(
                n == 0 || digest(&history.events[n - 1])? == head,
                "audit fork"
            );
            n
        } else {
            0
        };
        for event in &history.events[start..] {
            let Some(item) = channel.project(&cp.tenant, event)? else {
                continue;
            };
            let id = item["deliveryId"].as_str().context("missing delivery ID")?;
            let hash = item["digest"].as_str().context("missing digest")?;
            tx.execute(
                "INSERT OR IGNORE INTO pending VALUES(?1,?2,?3,0)",
                params![id, hash, item.to_string()],
            )?;
            let previous: String =
                tx.query_row("SELECT hash FROM pending WHERE id=?1", [id], |r| r.get(0))?;
            ensure!(previous == hash, "conflicting delivery");
        }
        tx.execute(
            "INSERT OR REPLACE INTO source VALUES(1,?1,?2,?3,?4)",
            params![pin, i64::try_from(cp.position)?, cp.digest, cp.generation],
        )?;
        tx.commit()?;
        Ok(())
    }
    async fn flush(&self, peer: &Peer, channel: Channel) -> Result<usize> {
        let rows = self
            .0
            .prepare("SELECT id,hash,body FROM pending WHERE delivered=0 ORDER BY rowid LIMIT 64")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut sent = 0;
        for (id, hash, raw) in rows {
            let body = parse_object(raw.as_bytes())?;
            ensure!(
                body["deliveryId"] == id
                    && body["digest"] == hash
                    && digest(&body["payload"])? == hash,
                "corrupt delivery"
            );
            let (status, receipt) = peer.post(channel.path(), &body).await?;
            ensure!(
                status == 200 && receipt == json!({"deliveryId":id,"digest":hash,"accepted":true}),
                "unconfirmed callback"
            );
            sent += self.0.execute(
                "UPDATE pending SET delivered=1,body=NULL WHERE id=?1 AND hash=?2 AND delivered=0",
                params![id, hash],
            )?;
        }
        Ok(sent)
    }
}

/// A failed transfer leaves a stable delivery ID for the receiver to deduplicate.
/// Send only to the administrator's fixed endpoint and its enrolled trust roots.
pub async fn run(config: &Path, evidence: &Path) -> Result<Value> {
    let cfg: Config = serde_json::from_value(parse_object(&fs::read(config)?)?)?;
    ensure!(valid_id(&cfg.tenant), "invalid tenant");
    let base = config.parent().context("missing configuration directory")?;
    let key = VerifyingKey::from_bytes(
        &hex::decode(&cfg.witness_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid key"))?,
    )?;
    ensure!(!key.is_weak(), "invalid key");
    let mut bytes = Vec::new();
    fs::File::open(evidence)?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 16 * 1024 * 1024, "oversize witness snapshot");
    let history: Evidence = serde_json::from_value(parse_object(&bytes)?)?;
    history.verify(&cfg.tenant, &key)?;
    let (peer, pin) = Peer::pinned(base, cfg.destination)?;
    let binding = digest(&(
        "actors/relay/v1",
        &cfg.tenant,
        &cfg.witness_key,
        cfg.channel,
        pin,
    ))?;
    let mut queue = Outbox(Connection::open(base.join(cfg.database))?);
    queue.append(&binding, cfg.channel, &history)?;
    let sent = queue.flush(&peer, cfg.channel).await?;
    let pending: i64 =
        queue
            .0
            .query_row("SELECT count(*) FROM pending WHERE delivered=0", [], |r| {
                r.get(0)
            })?;
    Ok(
        json!({"channel":cfg.channel,"position":history.checkpoint.position,"delivered":sent,"pending":pending}),
    )
}
