//! Only disposable SQLite journals and test-only signing keys. Exercise the
//! actual offline command across process boundaries as well as stale writers.
use anyhow::{Result, ensure};
use ed25519_dalek::{Signer, SigningKey};
use litek8s_actors::{
    contract::{CASES, verify_cases},
    domain::Authority,
    policy::Engine,
    rehearsal::proposal,
    store::{Gate, Journal, retirement::Action},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Barrier,
    thread,
};

const CLIENT: &str = "user/ana";
const ID: &str = "same-operation";
const JOB: &str = "same-attempt";
const NORTH: &str = "north";
const SOUTH: &str = "south";

fn facts(tenant: &str) -> Result<Authority> {
    let mut a = Authority::fixture(&verify_cases(CASES)?["fixture"], Engine::Cel)?;
    a.tenant = tenant.to_owned();
    a.account = format!("inventory/{tenant}");
    Ok(a)
}

fn pending(db: &mut Journal, tenant: &str, key: &SigningKey) -> Result<Authority> {
    let a = facts(tenant)?;
    db.enroll_with_retirement_key(&a, Some(&key.verifying_key()))?;
    db.write(tenant, 10, |site| {
        let p = proposal(&verify_cases(CASES)?["fixture"])?;
        let operation = site.propose(ID, CLIENT, p, JOB)?;
        assert_eq!(operation.status, "pending");
        Ok(())
    })?;
    Ok(a)
}

fn suspend(db: &mut Journal, tenant: &str) -> Result<()> {
    db.write(tenant, 11, |site| {
        site.cancel(&mut site.get(ID)?)?;
        site.a.suspended = true;
        Ok(())
    })
}

fn plan(path: &Path, tenant: &str) -> Result<Value> {
    Action::Plan {
        journal: path.into(),
        tenant: tenant.into(),
    }
    .run()
}
fn authorize(dir: &Path, plan: &Value, key: &SigningKey) -> Result<PathBuf> {
    let request = &plan["request"];
    let input = serde_jcs::to_vec(&("litek8s/actors/retire-sqlite-tenant/v1", request))?;
    assert_eq!(plan["signingInput"], std::str::from_utf8(&input)?);
    let signature = hex::encode(key.sign(&input).to_bytes());
    let path = dir.join("authorization.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({"request":request,"signature":signature}))?,
    )?;
    Ok(path)
}
fn apply(path: &Path, tenant: &str, authorization: &Path) -> Result<Value> {
    Action::Apply {
        journal: path.into(),
        tenant: tenant.into(),
        authorization: authorization.into(),
    }
    .run()
}
fn cli(path: &Path, op: &str, auth: Option<&Path>) -> Result<Value> {
    let mut c = Command::new(env!("CARGO_BIN_EXE_litek8s-actors"));
    c.args(["retirement", op, "--tenant", NORTH, "--journal"])
        .arg(path);
    if let Some(auth) = auth {
        c.arg("--authorization").arg(auth);
    }
    let out = c.output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[test]
fn single_tenant_retirement_preserves_essential_evidence_and_the_neighbor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("actors.sqlite");
    let key = SigningKey::from_bytes(&[19; 32]);
    let other = SigningKey::from_bytes(&[67; 32]);
    let mut db = Journal::open(&path)?;
    let a = pending(&mut db, NORTH, &key)?;
    pending(&mut db, SOUTH, &other)?;
    let before = db.write(SOUTH, 11, |s| s.events(0))?;
    assert!(plan(&path, NORTH).is_err());
    suspend(&mut db, NORTH)?;
    let evidence = db.write(NORTH, 12, |s| s.events(0))?;
    let plan = cli(&path, "plan", None)?;
    assert_eq!(plan["request"]["rows"]["operations"], 1);
    assert!(!plan.to_string().contains(CLIENT));
    let auth = authorize(dir.path(), &plan, &key)?;
    let report = cli(&path, "apply", Some(&auth))?;
    assert_eq!(report["retired"], true);
    assert_eq!(report["reuseAllowed"], false);
    assert_eq!(report["generation"], 2);
    assert_eq!(report["physicalErasureVerified"], false);
    assert!(!report["pendingCustody"].as_array().unwrap().is_empty());
    assert_eq!(report, cli(&path, "status", None)?);
    assert!(cli(&path, "apply", Some(&auth)).is_err());
    assert!(db.write(NORTH, 13, |_| Ok(())).is_err());
    assert!(db.enroll(&a).is_err());
    assert!(
        db.enroll_with_retirement_key(&a, Some(&key.verifying_key()))
            .is_err()
    );
    let mut fresh = Journal::open(&path)?;
    assert!(
        fresh
            .enroll_with_retirement_key(&a, Some(&key.verifying_key()))
            .is_err()
    );
    assert!(fresh.write(NORTH, 14, |s| s.get(ID)).is_err());
    fresh.write(SOUTH, 14, |s| {
        assert_eq!(s.events(0)?, before);
        let mut op = s.get(ID)?;
        assert_eq!(op.subject, CLIENT);
        let digest = op.digest.clone();
        assert!(s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?);
        Ok(())
    })?;
    let conn = Connection::open(&path)?;
    for statement in [
        "UPDATE sites SET locked=0 WHERE tenant=?1",
        "DELETE FROM sites WHERE tenant=?1",
        "INSERT OR REPLACE INTO sites(tenant,facts) VALUES(?1,'{}')",
        "INSERT INTO audit VALUES(?1,999,'','','{}')",
        "DELETE FROM audit WHERE tenant=?1",
    ] {
        assert!(conn.execute(statement, [NORTH]).is_err(), "{statement}");
    }
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM operations WHERE tenant=?1",
            [NORTH],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    let last: String = conn.query_row(
        "SELECT payload FROM audit WHERE tenant=?1 ORDER BY position DESC LIMIT 1",
        [NORTH],
        |r| r.get(0),
    )?;
    let event: Value = serde_json::from_str(&last)?;
    assert_eq!(event["kind"], "tenantRetired");
    assert_eq!(event["previous"], evidence["head"]);
    assert_eq!(report, cli(&path, "status", None)?);
    Ok(())
}

#[test]
fn a_scoped_signature_cannot_be_substituted_replayed_or_applied_after_state_changes() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("actors.sqlite");
    let copy = dir.path().join("other.sqlite");
    let key = SigningKey::from_bytes(&[19; 32]);
    let outsider = SigningKey::from_bytes(&[20; 32]);
    let mut db = Journal::open(&path)?;
    let a = pending(&mut db, NORTH, &key)?;
    pending(&mut db, SOUTH, &key)?;
    assert!(
        db.enroll_with_retirement_key(&a, Some(&outsider.verifying_key()))
            .is_err()
    );
    assert!(db.enroll(&a).is_err());
    let unkeyed = facts("legacy")?;
    db.enroll(&unkeyed)?;
    assert!(
        db.enroll_with_retirement_key(&unkeyed, Some(&key.verifying_key()))
            .is_err()
    );
    suspend(&mut db, NORTH)?;
    suspend(&mut db, SOUTH)?;
    let mut other = Journal::open(&copy)?;
    pending(&mut other, NORTH, &key)?;
    suspend(&mut other, NORTH)?;
    let original = plan(&path, NORTH)?;
    let auth = authorize(dir.path(), &original, &outsider)?;
    assert!(apply(&path, NORTH, &auth).is_err());
    let auth = authorize(dir.path(), &original, &key)?;
    assert!(apply(&path, SOUTH, &auth).is_err());
    assert!(apply(&copy, NORTH, &auth).is_err());
    for (field, value) in [
        ("issuedAt", json!(1)),
        ("expiresAt", json!(1)),
        ("generation", json!(2)),
    ] {
        let mut wrong = original["request"].clone();
        wrong[field] = value;
        let s = serde_jcs::to_vec(&("litek8s/actors/retire-sqlite-tenant/v1", &wrong))?;
        fs::write(
            &auth,
            serde_json::to_vec(
                &json!({"request":wrong,"signature":hex::encode(key.sign(&s).to_bytes())}),
            )?,
        )?;
        assert!(apply(&path, NORTH, &auth).is_err());
    }
    let auth = authorize(dir.path(), &original, &key)?;
    db.write(NORTH, 15, |s| {
        s.db.execute(
            "INSERT INTO gateway_nonces VALUES(?1,'opaque',100)",
            [NORTH],
        )?;
        Ok(())
    })?;
    assert!(apply(&path, NORTH, &auth).is_err());
    let auth = authorize(dir.path(), &plan(&path, NORTH)?, &key)?;
    db.write(NORTH, 16, |s| s.event("changed", json!({})))?;
    assert!(apply(&path, NORTH, &auth).is_err());
    let auth = authorize(dir.path(), &plan(&path, NORTH)?, &key)?;
    let barrier = Barrier::new(2);
    let race = || {
        barrier.wait();
        apply(&path, NORTH, &auth)
    };
    let (one, two) = thread::scope(|scope| {
        let other = scope.spawn(race);
        let first = race();
        (first, other.join().unwrap())
    });
    assert_ne!(one.is_ok(), two.is_ok());
    assert!(db.write(NORTH, 17, |_| Ok(())).is_err());
    assert!(plan(&path, SOUTH).is_ok());
    Ok(())
}

#[test]
fn reject_pending_work_uncleaned_jobs_holds_claims_and_settled_history() -> Result<()> {
    for case in [
        "pending",
        "stopping",
        "hold",
        "issued",
        "settled",
        "missingBalance",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("actors.sqlite");
        let key = SigningKey::from_bytes(&[15; 32]);
        let mut db = Journal::open(&path)?;
        pending(&mut db, NORTH, &key)?;
        db.write(NORTH,11,|site|{
            let mut op=site.get(ID)?;
            let digest=op.digest.clone();
            match case {
                "pending"=>{},
                "stopping"=>{
                    site.cancel(&mut op)?;
                    site.db.execute("INSERT INTO actor_attempts VALUES(?1,?2,?3,1,1,1,?4)",rusqlite::params![NORTH,JOB,ID,json!({"phase":"stopping"}).to_string()])?;
                },
                _=>{
                    let p=op.proposal.clone();
                    assert!(site.decide(&mut op,"user/lee",1,&digest,"approve",true)?);
                    if case=="hold" {
                        assert!(!site.claim(&mut op,&p,JOB,Gate::Reserve(&key.verifying_key()))?);
                    } else {
                        assert!(site.claim(&mut op,&p,JOB,Gate::Immediate)?);
                        if case=="settled" {
                            assert!(site.receipt(&mut op,&json!({"tenant":NORTH,"providerAccount":site.a.account,
                                "operationId":ID,"digest":digest,"receiptId":"receipt","quantity":p.arguments.quantity,"micros":5,"closed":false}))?);
                        }
                        if case=="missingBalance" {
                            site.db.execute("DELETE FROM balances WHERE tenant=?1",[NORTH])?;
                        }
                    }
                }
            }
            site.a.suspended=true;
            Ok(())
        })?;
        let err = plan(&path, NORTH).unwrap_err().to_string();
        let expected = match case {
            "pending" => "unresolved operation",
            "stopping" => "runner cleanup",
            _ => "financial history",
        };
        assert!(err.contains(expected), "{case}: {err}");
        db.write(NORTH, 12, |s| s.get(ID))?;
    }
    Ok(())
}

#[test]
fn refuse_missing_aliased_or_changed_storage_before_deleting_anything() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    assert!(plan(&path, NORTH).is_err());
    assert!(!path.exists());
    let key = SigningKey::from_bytes(&[23; 32]);
    let mut db = Journal::open(&path)?;
    pending(&mut db, NORTH, &key)?;
    suspend(&mut db, NORTH)?;
    pending(&mut db, SOUTH, &key)?;
    let auth = authorize(dir.path(), &plan(&path, NORTH)?, &key)?;
    assert!(apply(&path, NORTH, &path).is_err());
    #[cfg(unix)]
    {
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&path, &alias)?;
        assert!(apply(&alias, NORTH, &auth).is_err());
        fs::remove_file(alias)?;
    }
    let sql = Connection::open(&path)?;
    sql.execute_batch("CREATE TABLE unexpected(tenant TEXT);")?;
    assert!(apply(&path, NORTH, &auth).is_err());
    sql.execute_batch(
        "DROP TABLE unexpected;
        CREATE TRIGGER foreign_cleanup AFTER DELETE ON operations
        BEGIN DELETE FROM sources WHERE tenant='south'; END;",
    )?;
    assert!(apply(&path, NORTH, &auth).is_err());
    sql.execute_batch("DROP TRIGGER foreign_cleanup;")?;
    let raw = fs::read_to_string(&auth)?;
    let double = raw.replacen('{', "{\"signature\":\"duplicate\",", 1);
    fs::write(&auth, double)?;
    assert!(apply(&path, NORTH, &auth).is_err());
    fs::write(&auth, raw)?;
    db.write(NORTH, 17, |s| s.get(ID))?;
    db.write(SOUTH, 17, |s| s.get(ID))?;
    apply(&path, NORTH, &auth)?;
    db.write(SOUTH, 18, |s| s.get(ID))?;
    Ok(())
}
