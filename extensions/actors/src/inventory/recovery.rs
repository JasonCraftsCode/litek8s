//! Recovery reads a prefix of an append-only, per-account receipt log. Obtain
//! the initial cursor over the authenticated channel *after* fencing writers.
//! Persist that checkpoint independently when protection against rollback of
//! the inventory itself is required. A page alone cannot prove freshness.

use super::{Inventory, scope};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) fn link(previous: &str, receipt: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_jcs::to_vec(&(
        previous, receipt,
    ))?)))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub tenant: String,
    pub provider_account: String,
    pub generation: i64,
    pub position: i64,
    pub hash: String,
    pub end: i64,
    pub end_hash: String,
}

impl Cursor {
    pub(super) fn current(db: &Connection, tenant: &str, account: &str) -> Result<Self> {
        scope(tenant, account)?;
        let (generation, end, end_hash) = db.query_row(
            "SELECT generation,position,head FROM inventory_accounts WHERE tenant=?1 AND account=?2",
            (tenant, account), |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).optional()?.unwrap_or((1,0,String::new()));
        Ok(Self {
            tenant: tenant.to_owned(),
            provider_account: account.to_owned(),
            generation,
            position: 0,
            hash: String::new(),
            end,
            end_hash,
        })
    }

    pub fn complete(&self) -> bool {
        self.position == self.end && self.hash == self.end_hash
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub cursor: Cursor,
    pub receipts: Vec<Value>,
}

impl Page {
    /// Check against the last *verified* cursor, including on the final page.
    pub fn verify(&self, previous: &Cursor) -> Result<()> {
        let mut next = previous.clone();
        ensure!(
            !self.receipts.is_empty() || previous.complete(),
            "missing inventory page"
        );
        for receipt in &self.receipts {
            ensure!(
                next.position < next.end
                    && receipt["tenant"] == next.tenant
                    && receipt["providerAccount"] == next.provider_account,
                "wrong recovery scope or length"
            );
            next.position += 1;
            next.hash = link(&next.hash, receipt)?;
        }
        ensure!(
            next == self.cursor && (next.position != next.end || next.complete()),
            "inventory recovery gap"
        );
        Ok(())
    }
}

impl Inventory {
    pub fn snapshot(&self, tenant: &str, account: &str) -> Result<Cursor> {
        let db = self.connection()?;
        Cursor::current(&db, tenant, account)
    }

    pub fn list(&self, cursor: &Cursor, limit: u32) -> Result<Page> {
        ensure!((1..=64).contains(&limit), "invalid inventory page size");
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let (tenant, account) = (&cursor.tenant, &cursor.provider_account);
        let state = Cursor::current(&tx, tenant, account)?;
        ensure!(
            cursor.generation == state.generation
                && cursor.position >= 0
                && cursor.position <= cursor.end
                && cursor.end <= state.end,
            "invalid inventory snapshot"
        );
        let check =
            |position, hash: &str| -> Result<()> {
                if position == 0 {
                    ensure!(hash.is_empty(), "invalid initial position");
                } else {
                    let actual: String = tx.query_row(
                    "SELECT head FROM reservations WHERE tenant=?1 AND account=?2 AND position=?3",
                    params![tenant,account,position], |r| r.get(0))?;
                    ensure!(actual == hash, "invalid inventory checkpoint");
                }
                Ok(())
            };
        check(cursor.end, &cursor.end_hash)?;
        check(cursor.position, &cursor.hash)?;
        let mut stmt = tx.prepare(
            "SELECT position,receipt,head FROM reservations
             WHERE tenant=?1 AND account=?2 AND position>?3 AND position<=?4
             ORDER BY position LIMIT ?5",
        )?;
        let mut rows = stmt.query(params![tenant, account, cursor.position, cursor.end, limit])?;
        let mut page = Page {
            cursor: cursor.clone(),
            receipts: Vec::new(),
        };
        while let Some(row) = rows.next()? {
            page.cursor.position = row.get(0)?;
            page.cursor.hash = row.get(2)?;
            page.receipts
                .push(serde_json::from_str(&row.get::<_, String>(1)?)?);
        }
        page.verify(cursor)?;
        Ok(page)
    }
}
