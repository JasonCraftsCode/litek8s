//! Synthetic inventory has its own SQLite file and no access to the actor journal.
//! The reservation row *is* the effect and its final receipt. A zero row is a
//! permanent tombstone in the same key space, including across writer changes.

mod recovery;
mod service;
pub use recovery::{Cursor, Page};
pub use service::run;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub struct Inventory(Mutex<Connection>);

/// Initial on-hand quantity of the synthetic SKU in each warehouse.
pub(crate) const INITIAL_STOCK: u32 = 3;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Order<'a> {
    pub tenant: &'a str,
    pub provider_account: &'a str,
    pub operation_id: &'a str,
    pub digest: &'a str,
    pub order: &'a str,
    pub revision: u64,
    pub sku: &'a str,
    pub warehouse: &'a str,
    pub quantity: u32,
    pub generation: i64,
}

pub(crate) fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn scope(tenant: &str, account: &str) -> Result<()> {
    ensure!(
        valid_id(tenant) && account == format!("inventory/{tenant}"),
        "wrong inventory scope"
    );
    Ok(())
}

impl<'a> Order<'a> {
    pub(crate) fn parse(body: &'a Value) -> Result<Self> {
        let order = Self::deserialize(body).context("invalid inventory order")?;
        scope(order.tenant, order.provider_account)?;
        ensure!(
            valid_id(order.operation_id)
                && order.digest.len() == 64
                && order.digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid operation binding"
        );
        // The synthetic catalog has one immutable order revision and SKU.
        ensure!(
            order.order == "R-17"
                && order.revision == 6
                && order.sku == "SKU-42"
                && matches!(order.warehouse, "West" | "East")
                && (1..=3).contains(&order.quantity),
            "inventory precondition failed"
        );
        Ok(order)
    }

    pub(crate) fn receipt(&self, closed: bool) -> Value {
        json!({
            "tenant":self.tenant, "providerAccount":self.provider_account, "operationId":self.operation_id,
            "digest":self.digest, "receiptId":format!("reservation-{:x}", Sha256::digest(self.operation_id)),
            "quantity":if closed { 0 } else { self.quantity }, "micros":if closed { 0 } else { 42 },
            "closed":closed
        })
    }
}

impl Inventory {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path).context("open synthetic inventory")?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS inventory_accounts(
                 tenant TEXT, account TEXT, generation INTEGER NOT NULL CHECK(generation>0),
                 position INTEGER NOT NULL DEFAULT 0, head TEXT NOT NULL DEFAULT '',
                 PRIMARY KEY(tenant,account)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS reservations(
                 tenant TEXT, account TEXT, operation TEXT, position INTEGER NOT NULL,
                 warehouse TEXT NOT NULL, requested INTEGER NOT NULL, quantity INTEGER NOT NULL,
                 receipt TEXT NOT NULL, head TEXT NOT NULL,
                 PRIMARY KEY(tenant,account,operation),
                 UNIQUE(tenant,account,position),
                 FOREIGN KEY(tenant,account) REFERENCES inventory_accounts(tenant,account)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS inventory_allocated
               ON reservations(tenant,account,warehouse,quantity) WHERE quantity>0;",
        )
        .context("initialize inventory ledger")?;
        Ok(Self(Mutex::new(db)))
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("inventory writer failed"))
    }

    /// Operator-only. Ordinary requests can neither select nor advance a fence.
    pub fn fence(&self, tenant: &str, account: &str, generation: i64) -> Result<()> {
        scope(tenant, account)?;
        let db = self.connection()?;
        ensure!(
            db.execute(
                "INSERT INTO inventory_accounts(tenant,account,generation) VALUES(?1,?2,?3)
             ON CONFLICT(tenant,account) DO UPDATE SET generation=excluded.generation
             WHERE generation <= excluded.generation",
                params![tenant, account, generation]
            )? == 1,
            "stale inventory generation"
        );
        Ok(())
    }

    pub fn deliver(&self, order: &Value) -> Result<Value> {
        self.record(order, false)
    }

    pub fn close(&self, order: &Value) -> Result<Value> {
        self.record(order, true)
    }

    pub fn lookup(&self, order: &Value) -> Result<Option<Value>> {
        self.read(order, Self::existing)
    }

    /// Stock is local to one warehouse. The separate order limit applies
    /// across warehouses. A stock query never occupies a reservation ID.
    pub fn stock(&self, body: &Value) -> Result<Value> {
        self.read(body, |db, order| {
            let reserved: u32 = db.query_row(
                "SELECT coalesce(sum(quantity),0) FROM reservations
                 WHERE tenant=?1 AND account=?2 AND warehouse=?3 AND quantity>0",
                params![order.tenant, order.provider_account, order.warehouse],
                |row| row.get(0),
            )?;
            let available = INITIAL_STOCK
                .checked_sub(reserved)
                .context("inconsistent inventory")?;
            let mut result = body.clone();
            result["available"] = json!(available);
            Ok(result)
        })
    }

    fn read<T>(
        &self,
        order: &Value,
        query: impl FnOnce(&Connection, &Order<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let order = Order::parse(order)?;
        let state = Cursor::current(&tx, order.tenant, order.provider_account)?;
        ensure!(
            state.generation == order.generation,
            "stale inventory generation"
        );
        query(&tx, &order)
    }

    fn existing(db: &Connection, order: &Order<'_>) -> Result<Option<Value>> {
        let row = db
            .query_row(
                "SELECT warehouse,requested,quantity,receipt FROM reservations
             WHERE tenant=?1 AND account=?2 AND operation=?3",
                params![order.tenant, order.provider_account, order.operation_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, u32>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((warehouse, requested, quantity, receipt)) = row else {
            return Ok(None);
        };
        let receipt: Value = serde_json::from_str(&receipt)?;
        ensure!(
            warehouse == order.warehouse
                && requested == order.quantity
                && receipt == order.receipt(quantity == 0)
                && receipt["quantity"] == quantity,
            "conflicting inventory operation"
        );
        Ok(Some(receipt))
    }

    fn record(&self, body: &Value, close: bool) -> Result<Value> {
        let mut db = self.connection()?;
        // Serialize independent connections before checking the fence, prior
        // outcome and aggregate limit. Never free this slot on generation change.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let order = Order::parse(body)?;
        let (tenant, account) = (order.tenant, order.provider_account);
        let state = Cursor::current(&tx, tenant, account)?;
        ensure!(
            state.generation == order.generation,
            "stale inventory generation"
        );
        if let Some(receipt) = Self::existing(&tx, &order)? {
            ensure!(close || receipt["closed"] == false, "operation closed");
            return Ok(receipt);
        }
        let quantity = if close { 0 } else { order.quantity };
        if !close {
            // This provider has one order and SKU. Both warehouses count.
            let used: u32 = tx.query_row(
                "SELECT coalesce(sum(quantity),0) FROM reservations
                 WHERE tenant=?1 AND account=?2 AND quantity>0",
                (tenant, account),
                |r| r.get(0),
            )?;
            ensure!(used + quantity <= 3, "order quantity exhausted");
        }
        let receipt = order.receipt(close);
        let position = state.end.checked_add(1).context("inventory ledger full")?;
        let head = recovery::link(&state.end_hash, &receipt)?;
        tx.execute(
            "INSERT INTO inventory_accounts(tenant,account,generation,position,head)
                    VALUES(?1,?2,?3,?4,?5) ON CONFLICT(tenant,account)
                    DO UPDATE SET position=excluded.position,head=excluded.head",
            params![tenant, account, order.generation, position, head],
        )?;
        tx.execute("INSERT INTO reservations(tenant,account,operation,position,warehouse,requested,quantity,receipt,head)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![tenant,account,order.operation_id,position,order.warehouse,order.quantity,quantity,
                serde_json::to_string(&receipt)?,head])?;
        tx.commit().context("commit inventory outcome")?;
        Ok(receipt)
    }

    pub fn counts(&self, tenant: &str, account: &str) -> Result<(u64, u64)> {
        scope(tenant, account)?;
        let (effects, markers): (i64, i64) = self.connection()?.query_row(
            "SELECT count(*) FILTER(WHERE quantity>0), count(*) FILTER(WHERE quantity=0)
             FROM reservations WHERE tenant=?1 AND account=?2",
            (tenant, account),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((effects.try_into()?, markers.try_into()?))
    }
}

#[cfg(test)]
mod tests;
