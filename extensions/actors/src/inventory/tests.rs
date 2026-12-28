use super::*;
use std::sync::Barrier;
use tempfile::tempdir;

const TENANT: &str = "shop-8";
const ACCOUNT: &str = "inventory/shop-8";

pub(super) fn order(id: &str) -> Value {
    json!({"tenant":TENANT,"providerAccount":ACCOUNT,"operationId":id,
        "digest":"a".repeat(64),"order":"R-17","revision":6,"sku":"SKU-42",
        "warehouse":"West","quantity":3,"generation":1})
}

#[test]
fn same_key_is_immutable_including_after_restart() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let input = order("op41");
    let db = Inventory::open(&path)?;
    assert!(db.lookup(&input)?.is_none());
    let receipt = db.deliver(&input)?;
    assert_eq!(receipt["micros"], 42);
    assert_eq!(receipt["quantity"], 3);
    drop(db);
    let db = Inventory::open(&path)?;
    assert_eq!(db.lookup(&input)?.unwrap(), receipt);
    assert_eq!(db.close(&input)?, receipt);
    assert_eq!(db.deliver(&input)?, receipt);
    for (field, changed) in [
        ("digest", json!("b".repeat(64))),
        ("digest", json!("?")),
        ("providerAccount", json!("inventory/other")),
        ("tenant", json!("other")),
        ("generation", json!(2)),
        ("operationId", json!("../close")),
        ("warehouse", json!("East")),
        ("revision", json!(7)),
        ("order", json!("R-18")),
        ("sku", json!("SKU-81")),
        ("quantity", json!(2)),
        ("quantity", json!("3")),
        ("quantity", json!(0)),
        ("quantity", json!(4)),
        ("issuer", json!("injected")),
    ] {
        let mut bad = input.clone();
        bad[field] = changed;
        assert!(db.lookup(&bad).is_err(), "{field}");
        assert!(db.close(&bad).is_err(), "{field}");
        assert!(db.deliver(&bad).is_err(), "{field}");
    }
    let mut foreign = input.clone();
    foreign["tenant"] = json!("shop-9");
    foreign["providerAccount"] = json!("inventory/shop-9");
    assert!(db.lookup(&foreign)?.is_none());
    assert_eq!(db.deliver(&foreign)?["tenant"], "shop-9");
    assert_eq!(db.counts(TENANT, ACCOUNT)?, (1, 0));
    Ok(())
}

#[test]
fn missing_lookup_keeps_operation_open_but_closure_is_durable() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let input = order("op41");
    let db = Inventory::open(&path)?;
    assert!(db.lookup(&input)?.is_none());
    assert_eq!(db.counts(TENANT, ACCOUNT)?, (0, 0));
    let marker = db.close(&input)?;
    assert_eq!(marker["closed"], true);
    assert_eq!(marker["quantity"], 0);
    assert_eq!(marker["micros"], 0);
    drop(db);
    let db = Inventory::open(&path)?;
    assert_eq!(db.close(&input)?, marker);
    assert!(db.deliver(&input).is_err());
    assert_eq!(db.lookup(&input)?.unwrap(), marker);
    assert_eq!(db.counts(TENANT, ACCOUNT)?, (0, 1));
    Ok(())
}

#[test]
fn independent_writers_race_delivery_against_close_and_the_last_unit() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let left = Inventory::open(&path)?;
    let right = Inventory::open(&path)?;
    let gate = Barrier::new(2);
    let input = order("op41");
    let (write, close) = std::thread::scope(|s| {
        let write = s.spawn(|| {
            gate.wait();
            left.deliver(&input)
        });
        gate.wait();
        let close = right.close(&input);
        (write.join().unwrap(), close)
    });
    let receipt = close?;
    assert_eq!(left.lookup(&input)?.unwrap(), receipt);
    if receipt["closed"] == true {
        assert!(write.is_err());
        assert_eq!(left.counts(TENANT, ACCOUNT)?, (0, 1));
    } else {
        assert_eq!(write?, receipt);
        assert_eq!(left.counts(TENANT, ACCOUNT)?, (1, 0));
    }

    let unit = |id, warehouse, quantity| {
        let mut body = order(id);
        body["tenant"] = json!("second");
        body["providerAccount"] = json!("inventory/second");
        body["quantity"] = json!(quantity);
        body["warehouse"] = json!(warehouse);
        body
    };
    left.deliver(&unit("first", "West", 2))?;
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            gate.wait();
            left.deliver(&unit("a", "West", 1))
        });
        gate.wait();
        let b = right.deliver(&unit("b", "East", 1));
        (a.join().unwrap(), b)
    });
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(left.counts("second", "inventory/second")?, (2, 0));
    Ok(())
}

#[test]
fn operator_fence_survives_restart_and_preserves_reconciliation() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let stale = Inventory::open(&path)?;
    let mut input = order("op41");
    let effect = stale.deliver(&input)?;
    let cursor = stale.snapshot(TENANT, ACCOUNT)?;
    Inventory::open(&path)?.fence(TENANT, ACCOUNT, 2)?;
    let current = Inventory::open(&path)?;
    assert!(current.fence(TENANT, ACCOUNT, 1).is_err());
    assert!(stale.deliver(&input).is_err());
    assert!(stale.close(&order("op42")).is_err());
    assert!(stale.list(&cursor, 10).is_err());
    input["generation"] = json!(2);
    assert_eq!(current.lookup(&input)?.unwrap(), effect);
    assert_eq!(current.close(&input)?, effect);
    Ok(())
}

#[test]
fn snapshot_excludes_later_writes_detects_gaps_and_proves_the_end() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let db = Inventory::open(&path)?;
    let empty = db.snapshot(TENANT, ACCOUNT)?;
    let effect = db.deliver(&order("op41"))?;
    db.close(&order("op43"))?;
    db.close(&order("op42"))?;
    let start = db.snapshot(TENANT, ACCOUNT)?;
    assert!(empty.complete());
    assert!(db.list(&empty, 1)?.receipts.is_empty());
    assert!(!start.complete());
    let first = db.list(&start, 1)?;
    assert_eq!(first.receipts, vec![effect]);
    first.verify(&start)?;
    db.close(&order("op44"))?;
    let second = db.list(&first.cursor, 1)?;
    assert!(!second.cursor.complete());
    let mut last = db.list(&second.cursor, 1)?;
    assert!(last.cursor.complete());
    last.verify(&second.cursor)?;
    assert!(last.verify(&first.cursor).is_err());
    last.receipts[0]["micros"] = json!(1);
    assert!(last.verify(&second.cursor).is_err());
    let mut foreign = first.cursor;
    foreign.tenant = "shop-9".into();
    foreign.provider_account = "inventory/shop-9".into();
    assert!(db.list(&foreign, 1).is_err());
    assert_eq!(db.snapshot(TENANT, ACCOUNT)?.end, 4);
    assert!(db.list(&start, 0).is_err());
    assert!(db.list(&start, 65).is_err());
    // Loss inside the provider, including the retained high-water row.
    let fault = Connection::open(&path)?;
    fault.execute("DELETE FROM reservations WHERE position=2", [])?;
    assert!(db.list(&start, 64).is_err());
    fault.execute("DELETE FROM reservations WHERE position=3", [])?;
    assert!(db.list(&start, 1).is_err());
    Ok(())
}

#[test]
fn failed_insert_rolls_back_both_snapshot_position_and_reservation() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("provider.db");
    let db = Inventory::open(&path)?;
    let fault = Connection::open(&path)?;
    fault.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON reservations
                         BEGIN SELECT RAISE(ABORT,'failed storage'); END;",
    )?;
    assert!(db.deliver(&order("op41")).is_err());
    assert!(db.close(&order("op41")).is_err());
    assert_eq!(db.snapshot(TENANT, ACCOUNT)?.end, 0);
    assert!(db.lookup(&order("op41"))?.is_none());
    fault.execute_batch("DROP TRIGGER fail;")?;
    db.deliver(&order("op41"))?;
    assert_eq!(db.snapshot(TENANT, ACCOUNT)?.end, 1);
    Ok(())
}

#[test]
fn abrupt_exit_after_commit_does_not_lose_either_final_outcome() -> Result<()> {
    const CHILD: &str = "LITEK8S_INVENTORY_TEST_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let db = Inventory::open(Path::new(&path))?;
        db.deliver(&order("op41"))?;
        db.close(&order("op42"))?;
        // No clean SQLite shutdown, checkpoint, or reply to the client.
        std::process::exit(76);
    }
    let dir = tempdir()?;
    let path = dir.path().join("inventory.db");
    let status = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "inventory::tests::abrupt_exit_after_commit_does_not_lose_either_final_outcome",
        ])
        .env(CHILD, &path)
        .status()?;
    assert_eq!(status.code(), Some(76));
    let recovered = Inventory::open(&path)?;
    assert_eq!(recovered.lookup(&order("op41"))?.unwrap()["micros"], 42);
    assert!(recovered.deliver(&order("op42")).is_err());
    assert_eq!(recovered.counts(TENANT, ACCOUNT)?, (1, 1));
    Ok(())
}

#[test]
fn stock_counts_only_committed_reservations_at_the_selected_warehouse() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("inventory.db");
    let db = Inventory::open(&path)?;
    let mut read = order("read");
    assert_eq!(db.stock(&read)?["available"], 3);
    db.close(&order("closed"))?;
    let mut reserve = order("reservation");
    reserve["quantity"] = json!(2);
    db.deliver(&reserve)?;
    let start = db.snapshot(TENANT, ACCOUNT)?;
    assert_eq!(db.stock(&read)?["available"], 1);
    read["warehouse"] = json!("East");
    assert_eq!(db.stock(&read)?["available"], 3);
    let mut other = order("read");
    other["tenant"] = json!("shop-9");
    other["providerAccount"] = json!("inventory/shop-9");
    assert_eq!(db.stock(&other)?["available"], 3);
    assert_eq!(db.snapshot(TENANT, ACCOUNT)?, start);
    assert!(db.lookup(&read)?.is_none());
    read["revision"] = json!(5);
    assert!(db.stock(&read).is_err());
    Inventory::open(&path)?.fence(TENANT, ACCOUNT, 2)?;
    assert!(db.stock(&order("read")).is_err());
    Ok(())
}
