//! Real process exits, with independent inventory and journal files. The
//! parent opens the files again without relying on Rust drop handlers.
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signer, SigningKey};
use litek8s_actors::{
    contract::{CASES, verify_cases},
    domain::Authority,
    inventory::Inventory,
    policy::Engine,
    rehearsal::proposal,
    store::{Gate, Journal, Site},
};
use serde_json::Value;
use std::{env, path::Path, process::Command, sync::Barrier, thread};
const TENANT: &str = "shop-8";
const OP: &str = "op41";
const NOW: i64 = 100;

fn init(path: &Path) -> Result<Journal> {
    let f = &verify_cases(CASES)?["fixture"];
    let mut journal = Journal::open(path)?;
    journal.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    journal.write(TENANT, NOW, |s| {
        s.propose(OP, "user/ana", proposal(f)?, "job")?;
        Ok(())
    })?;
    Ok(journal)
}
fn approve(s: &Site<'_>, id: &str) -> Result<()> {
    let mut op = s.get(id)?;
    let digest = op.digest.clone();
    ensure!(
        s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?,
        "approval failed"
    );
    Ok(())
}
fn crash(root: &Path, phase: &str) -> Result<()> {
    let stop = |boundary: &str| {
        if phase == boundary {
            std::process::exit(81)
        }
    };
    let mut db = init(&root.join("db"))?;
    stop("proposed");
    db.write(TENANT, NOW, |s| {
        approve(s, OP)?;
        stop("review_in_tx");
        Ok(())
    })?;
    stop("reviewed");
    let signer = SigningKey::from_bytes(&[17; 32]);
    let key = signer.verifying_key();
    let challenge = db.write(TENANT, NOW, |s| {
        let mut o = s.get(OP)?;
        let p = o.proposal.clone();
        ensure!(
            !s.claim(&mut o, &p, "job", Gate::Reserve(&key))?,
            "premature issue"
        );
        stop("reserve_in_tx");
        o.witness.context("witness")
    })?;
    stop("reserved");
    let order = db.write(TENANT, NOW, |s| {
        let mut o = s.get(OP)?;
        let p = o.proposal.clone();
        let sig = signer.sign(challenge.as_bytes());
        ensure!(
            s.claim(&mut o, &p, "job", Gate::Acknowledge(&key, &sig))?,
            "missing issuance"
        );
        stop("issue_in_tx");
        Ok(o.order())
    })?;
    stop("issued");
    let store = Inventory::open(&root.join("inventory"))?;
    let receipt = store.deliver(&order)?;
    stop("delivered");
    db.write(TENANT, NOW, |s| {
        let mut o = s.get(OP)?;
        ensure!(s.receipt(&mut o, &receipt)?, "receipt refused");
        stop("receipt_in_tx");
        Ok(())
    })?;
    stop("settled");
    anyhow::bail!("unrecognized boundary")
}

#[test]
fn commit_boundaries() -> Result<()> {
    if let Ok(root) = env::var("ACTOR_TEST_EXIT_DIR") {
        return crash(Path::new(&root), &env::var("ACTOR_TEST_EXIT_PHASE")?);
    }
    for (phase, expected, held, issued, effects) in [
        ("proposed", "pending", 0, 0, 0),
        ("review_in_tx", "pending", 0, 0, 0),
        ("reviewed", "approved", 0, 0, 0),
        ("reserve_in_tx", "approved", 0, 0, 0),
        ("reserved", "reserved", 100, 0, 0),
        ("issue_in_tx", "reserved", 100, 0, 0),
        ("issued", "unknown", 100, 1, 0),
        ("delivered", "unknown", 100, 1, 1),
        ("receipt_in_tx", "unknown", 100, 1, 1),
        ("settled", "completed", 0, 1, 1),
    ] {
        let root = tempfile::tempdir()?;
        let exit = Command::new(env::current_exe()?)
            .args(["--exact", "commit_boundaries"])
            .env("ACTOR_TEST_EXIT_DIR", root.path())
            .env("ACTOR_TEST_EXIT_PHASE", phase)
            .status()?;
        assert_eq!(exit.code(), Some(81), "{phase}");
        let mut db = Journal::open(&root.path().join("db"))?;
        let store = Inventory::open(&root.path().join("inventory"))?;
        assert_eq!(
            store.counts(TENANT, "inventory/shop-8")?.0,
            effects,
            "{phase}"
        );
        let order = db.write(TENANT, NOW, |s| {
            let mut o = s.get(OP)?;
            let b = s.balance(OP)?;
            assert_eq!(o.status, expected, "{phase}");
            assert_eq!(b["heldMicros"], held, "{phase}");
            assert_eq!(b["claims"], issued, "{phase}");
            if issued == 1 || expected == "reserved" {
                let p = o.proposal.clone();
                assert!(!s.claim(&mut o, &p, "job", Gate::Immediate)?);
            }
            Ok(o.order())
        })?;
        if issued == 1 {
            let evidence = store.close(&order)?;
            db.write(TENANT, NOW, |s| {
                let mut o = s.get(OP)?;
                assert!(s.receipt(&mut o, &evidence)?);
                assert!(s.receipt(&mut o, &evidence)?);
                assert_eq!(s.balance(OP)?["spentMicros"], 42 * effects);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn budget_race_serializes_and_identical_keys_are_private() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let mut db = Journal::open(&path)?;
    let f = &verify_cases(CASES)?["fixture"];
    db.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    let mut db2 = Journal::open(&path)?;
    let mut other = Authority::fixture(&verify_cases(CASES)?["fixture"], Engine::Cedar)?;
    other.tenant = "other".into();
    other.account = "inventory/other".into();
    db.enroll(&other)?;
    let p = db.write(TENANT, NOW, |s| {
        let mut proposal = proposal(f)?;
        s.a.units = 6;
        s.propose(OP, "user/ana", proposal.clone(), "job")?;
        approve(s, OP)?;
        proposal.request_key = "second".into();
        s.propose("op42", "user/ana", proposal.clone(), "job")?;
        approve(s, "op42")?;
        Ok(proposal)
    })?;
    db.write("other", NOW, |s| {
        assert!(s.get(OP).is_err());
        s.propose("op42", "user/ana", p, "job")?;
        Ok(())
    })?;
    let barrier = Barrier::new(2);
    let run = |db: &mut Journal, id: &str| -> Result<(bool, Value, String)> {
        barrier.wait();
        db.write(TENANT, NOW, |s| {
            let mut o = s.get(id)?;
            let p = o.proposal.clone();
            let win = s.claim(&mut o, &p, "job", Gate::Immediate)?;
            Ok((win, s.balance(id)?, o.status))
        })
    };
    let (a, b) = thread::scope(|scope| -> Result<_> {
        let t = scope.spawn(|| run(&mut db, OP));
        let b = run(&mut db2, "op42")?;
        Ok((t.join().unwrap()?, b))
    })?;
    assert_ne!(a.0, b.0);
    let (winner, loser) = if a.0 { (a, b) } else { (b, a) };
    assert_eq!(winner.1["heldMicros"], 100);
    assert_eq!(loser.2, "budget_exceeded");
    db.write("other", NOW, |s| {
        assert_eq!(s.get("op42")?.status, "pending");
        assert_eq!(s.balance("op42")?["heldMicros"], 0);
        Ok(())
    })
}

#[test]
fn forged_ack_and_revocation_cannot_consume_a_hold() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = init(&root.path().join("db"))?;
    let key = SigningKey::from_bytes(&[18; 32]);
    let public = key.verifying_key();
    let sig = db.write(TENANT, NOW, |s| {
        approve(s, OP)?;
        let mut o = s.get(OP)?;
        let p = o.proposal.clone();
        assert!(!s.claim(&mut o, &p, "job", Gate::Reserve(&public))?);
        let sig = key.sign(o.witness.as_ref().unwrap().as_bytes());
        assert!(!s.claim(
            &mut o,
            &p,
            "job",
            Gate::Acknowledge(&public, &key.sign(b"other"))
        )?);
        assert_eq!(s.balance(OP)?["heldMicros"], 100);
        Ok(sig)
    })?;
    db.write(TENANT, NOW, |s| {
        s.a.suspended = true;
        Ok(())
    })?;
    db.write(TENANT, NOW, |s| {
        let mut o = s.get(OP)?;
        let p = o.proposal.clone();
        assert!(!s.claim(&mut o, &p, "job", Gate::Acknowledge(&public, &sig))?);
        assert_eq!(s.balance(OP)?["heldMicros"], 0);
        assert_eq!(s.balance(OP)?["claims"], 0);
        s.a.suspended = false;
        Ok(())
    })?;
    db.write(TENANT, NOW + 1, |s| {
        let mut o = s.get(OP)?;
        let p = o.proposal.clone();
        assert!(!o.valid_review(&s.a, s.now));
        assert!(!s.claim(&mut o, &p, "job", Gate::Immediate)?);
        assert_eq!(o.status, "pending");
        assert_eq!(s.balance(OP)?["claims"], 0);
        Ok(())
    })
}

#[test]
fn operator_recovers_a_late_effect_and_revocation_into_a_locked_copy() -> Result<()> {
    use std::fs;
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let run = |args: &[&str], expected: bool| -> Result<Value> {
        let output = Command::new(env!("CARGO_BIN_EXE_litek8s-actors"))
            .env_clear()
            .env("HOME", dir)
            .current_dir(dir)
            .arg("custody")
            .args(args)
            .output()?;
        ensure!(
            output.status.success() == expected,
            "unexpected custody result: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if expected {
            Ok(serde_json::from_slice(&output.stdout)?)
        } else {
            Ok(Value::Null)
        }
    };
    let f = &verify_cases(CASES)?["fixture"];
    let mut journal = Journal::open(&dir.join("writer"))?;
    journal.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    let backup = ["snapshot", "--journal", "writer", "--output", "backup"];
    assert_eq!(run(&backup, true)?["lockedTenants"], 1);
    run(&backup, false)?;
    let mut copy = Journal::open(&dir.join("backup"))?;
    copy.write(TENANT, NOW, |s| {
        assert!(s.locked && s.get(OP).is_err());
        Ok(())
    })?;
    drop(copy);
    let order = journal.write(TENANT, NOW, |s| {
        let p = proposal(f)?;
        s.propose(OP, "user/ana", p.clone(), "job")?;
        approve(s, OP)?;
        let mut o = s.get(OP)?;
        assert!(s.claim(&mut o, &p, "job", Gate::Immediate)?);
        Ok(o.order())
    })?;
    let inventory = Inventory::open(&dir.join("inventory"))?;
    let receipt = inventory.deliver(&order)?;
    let live = journal.write(TENANT, NOW + 1, |s| {
        assert!(s.receipt(&mut s.get(OP)?, &receipt)?);
        s.a.suspended = true;
        s.a.revision_of_grants += 1;
        Ok(s.a.clone())
    })?;
    drop(journal);
    fs::write(dir.join("current"), serde_json::to_vec(&live)?)?;
    let key = SigningKey::from_bytes(&[19; 32]);
    fs::write(dir.join("key"), hex::encode(key.to_bytes()))?;
    fs::write(
        dir.join("public"),
        hex::encode(key.verifying_key().to_bytes()),
    )?;
    let seal = [
        "seal",
        "--journal",
        "writer",
        "--inventory",
        "inventory",
        "--tenant",
        TENANT,
        "--generation",
        "1",
        "--custody",
        "archive",
        "--signing-key",
        "key",
    ];
    assert!(run(&seal, true)?["position"].as_u64().unwrap() > 1);
    run(&seal, false)?;
    assert!(inventory.deliver(&order).is_err());
    let restore = [
        "recover",
        "--backup",
        "backup",
        "--inventory",
        "inventory",
        "--custody",
        "archive",
        "--tenant",
        TENANT,
        "--public-key",
        "public",
        "--live-authority",
        "current",
    ];
    fs::write(
        dir.join("public"),
        hex::encode(SigningKey::from_bytes(&[28; 32]).verifying_key().to_bytes()),
    )?;
    run(&restore, false)?;
    Journal::open(&dir.join("backup"))?.write(TENANT, NOW + 2, |s| {
        assert!(s.locked && s.get(OP).is_err());
        Ok(())
    })?;
    fs::write(
        dir.join("public"),
        hex::encode(key.verifying_key().to_bytes()),
    )?;
    assert_eq!(run(&restore, true)?["writerGeneration"], 3);
    run(&restore, false)?;
    Journal::open(&dir.join("backup"))?.write(TENANT, NOW + 3, |s| {
        assert!(!s.locked && s.a.suspended);
        assert_eq!(s.balance(OP)?["claims"], 1);
        assert_eq!(s.balance(OP)?["spentMicros"], 42);
        assert_eq!(s.balance(OP)?["settledUnits"], 3);
        assert_eq!(s.get(OP)?.status, "completed");
        Ok(())
    })?;
    assert_eq!(inventory.counts(TENANT, "inventory/shop-8")?, (1, 0));
    Ok(())
}
