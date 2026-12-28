use super::*;
use crate::{
    domain::oversight::{Approved, Candidate, Record},
    store::{Gate, oversight::Signal},
};
use ed25519_dalek::{Signer, SigningKey};

const SHOP: &str = "shop-8";
const WATCH: &str = "service/watch";

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[91; 32])
}
fn config(path: &Path) -> Config {
    Config {
        reviewer: SERVICE.into(),
        owner: "user/sam".into(),
        public_key: Some(signer().verifying_key()),
        decisions_file: path.join("decisions.json"),
    }
}
fn publish(cfg: &Config, key: &SigningKey, statement: &Value) -> Result<()> {
    let signature = key.sign(&serde_jcs::to_vec(&(
        "litek8s-actors/stock-review/v1",
        statement,
    ))?);
    std::fs::write(
        &cfg.decisions_file,
        serde_json::to_vec(&json!({
            "a":{"statement":statement,"signature":hex::encode(signature.to_bytes())}
        }))?,
    )?;
    Ok(())
}
fn signal(s: &Site<'_>, a: &Assignment, sequence: i64, marker: &str) -> Result<()> {
    ensure!(
        s.ingest(
            a,
            &Signal {
                run: a.run.clone(),
                attempt: a.attempt.clone(),
                generation: a.generation,
                pod_uid: "pod-1".into(),
                grant_revision: 4,
                event_id: format!("test-{sequence}"),
                sequence,
                occurred_at: s.now,
                source: "monitoring".into(),
                marker: marker.into(),
                transfer_id: None
            }
        )? == "recorded"
    );
    Ok(())
}

fn fixture(path: &Path, cfg: &Config) -> Result<(Journal, Assignment, Value)> {
    let f = &verify_cases(CASES)?["fixture"];
    let mut a = Authority::fixture(f, Engine::Cel)?;
    let assignment = serde_json::from_value(json!({"id":"watch","tenant":SHOP,"revision":1,
        "supervisor":WATCH,"supervisorRevision":"service-v1","kind":"service","owner":"user/mira",
        "actor":SUPPORT,"mode":"observe","purpose":"preventUnauthorizedTransfers","route":"critical-on-call",
        "sources":["monitoring","denials"],"fields":["marker"],"permissions":[],"expiresAt":1600,
        "escalationSeconds":300,"rule":"blocked-transfers@1"}))?;
    let p = Candidate {
        assignment,
        owner: "user/mira".into(),
        proposed_at: 998,
        nonce: "test".into(),
        reason_digest: "test".into(),
        deadline: 1100,
        binding: "test".into(),
        basis: a.oversight_basis(1)?,
        digest: "test".into(),
    };
    a.oversight.insert(
        WATCH.into(),
        Record {
            revision: 1,
            current: Some(Approved {
                proposal: p,
                reviewer: "user/lee".into(),
                approved_at: 999,
            }),
            ..Record::default()
        },
    );
    let mut db = Journal::open(path)?;
    db.enroll(&a)?;
    let (work,statement)=db.write(SHOP,1000,|s|{
        let mut read=crate::rehearsal::proposal(f)?;
        read.action="inventory.lookup@1".into();
        read.arguments.quantity = 1;
        let run=json!({"run":"run","attempt":"a","generation":1,"deadline":1200,
            "placement":{"clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
            "image":format!("registry.test/job@sha256:{}","a".repeat(64)),
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}});
        let mut launch_request=read.clone();
        launch_request.request_key="launch".into();
        let mut launch=s.propose("run","user/ana",launch_request,"a")?;
        launch.intent["run"]=run.clone();
        launch.intent["approvedInput"]=json!(read);
        launch.intent["stockReview"]=cfg.report();
        launch.digest=digest(&launch.intent)?;
        let pin=launch.digest.clone();
        ensure!(s.decide(&mut launch,"user/lee",1,&pin,"approve",true)?);
        Queue::enqueue(s.db,SHOP,run,1000)?;
        for (index,event) in [
            json!({"type":"registered","jobUid":"job","accountUid":"sa"}),
            json!({"type":"starting"}),
            json!({"type":"running","podUid":"pod-1","podName":"agent-a-123","guardExpiry":1100,"grantRevision":4,"access":"fullControl"})
        ].into_iter().enumerate(){
            Queue::observe(s.db,SHOP,"a",json!({"generation":1,"revision":index+1,"observedAt":1000,"event":event}),1000)?;
        }
        let a=Queue::ready(s.db,SHOP,"a",1000)?;
        s.propose("read","user/ana",read.clone(),"a")?;
        let source=digest(&(SHOP,"a",1,"test-1"))?;
        let observation=digest(&("watch",1,source))?;
        let statement=json!({"decision":"approve","rule":"west-stock-totals@1","reviewer":"service/stock-review",
            "owner":"user/sam","tenant":SHOP,"actor":"agent/support","initiator":"user/ana","runId":"run",
            "requestRevision":2,"requestDigest":pin,"request":read,"destination":"service/inventory",
            "fields":["order","revision","sku","warehouse","available"],"maximumReads":1,"maximumMicros":0,
            "policyRevision":27,"authorityDigest":digest(&launch.intent["authority"])?,"generation":1,"attempt":"a",
            "attemptGeneration":1,"podUid":"pod-1","grantRevision":4,"healthEvidence":observation,
            "issuedAt":1001,"expiresAt":1006});
        Ok((a,statement))
    })?;
    Ok((db, work, statement))
}
fn call(s: &Site<'_>, cfg: &Config, a: &Assignment) -> Result<Reply> {
    execution::stock(s, &s.get("run")?, s.get("read")?, Some((cfg, a)))
}

#[test]
fn one_exact_read_rechecks_at_use_and_rolls_back_without_vote_or_effect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal.db");
    let cfg = config(dir.path());
    let (mut db, a, statement) = fixture(&path, &cfg)?;
    publish(&cfg, &signer(), &statement)?;
    db.write(SHOP, 1001, |s| {
        assert_eq!(call(s, &cfg, &a)?.0, 403, "no positive monitoring evidence");
        signal(s, &a, 1, "workerHealthy")?;
        assert_eq!(
            execution::stock(s, &s.get("run")?, s.get("read")?, None)?.0,
            403,
            "dropping settings must not bypass this launch"
        );
        let mut no_vote = s.get("run")?;
        no_vote.vote = None;
        assert_eq!(
            execution::stock(s, &no_vote, s.get("read")?, Some((&cfg, &a)))?.0,
            403
        );
        assert!(s.sources("a")?.is_empty());
        cfg.verify(s, &a, &s.get("run")?, &s.get("read")?)?;
        Ok(())
    })?;
    let rollback: Result<()> = db.write(SHOP, 1002, |s| {
        assert_eq!(call(s, &cfg, &a)?.0, 200);
        anyhow::bail!("rollback fixture")
    });
    assert!(rollback.is_err());
    db.write(SHOP, 1002, |s| {
        assert!(s.sources("a")?.is_empty());
        let (code, result) = call(s, &cfg, &a)?;
        assert_eq!(code, 200);
        assert_eq!(result["lookup"]["warehouse"], "West");
        assert_eq!(result["status"], "read_authorized");
        assert!(s.sources("a")?.contains("catalog"));
        let mut read = s.get("read")?;
        assert!(read.vote.is_none() && read.prior_reviews.is_empty());
        let p = read.proposal.clone();
        assert!(!s.claim(&mut read, &p, "a", Gate::Immediate)?);
        assert_eq!(s.balance("read")?["claims"], 0);
        Ok(())
    })?;
    drop(db);
    let mut db = Journal::open(&path)?;
    db.write(SHOP, 1003, |s| {
        assert_eq!(call(s, &cfg, &a)?.0, 403);
        let events = s.events(0)?;
        assert_eq!(
            events["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["event"]["kind"] == "stockReview")
                .count(),
            1
        );
        assert!(!events.to_string().contains("signature"));
        Ok(())
    })
}

#[test]
fn reject_substitutions_scope_expansion_stale_evidence_and_wrong_signer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg = config(dir.path());
    let (mut db, a, statement) = fixture(Path::new(":memory:"), &cfg)?;
    db.write(SHOP, 1001, |s| {
        signal(s, &a, 1, "workerHealthy")?;
        assert_eq!(call(s, &cfg, &a)?.0, 403);
        publish(&cfg, &SigningKey::from_bytes(&[92; 32]), &statement)?;
        assert_eq!(call(s, &cfg, &a)?.0, 403);
        for (pointer, value) in [
            ("/reviewer", json!(WATCH)),
            ("/tenant", json!("other")),
            ("/decision", json!("refuse")),
            ("/requestRevision", json!(1)),
            ("/requestDigest", json!("another")),
            ("/request/action", json!("inventory.reserve@1")),
            ("/request/target/warehouse", json!("East")),
            ("/request/target/revision", json!(7)),
            ("/request/arguments/quantity", json!(2)),
            ("/request/purpose/id", json!("other")),
            ("/fields", json!(["available", "other"])),
            ("/maximumReads", json!(2)),
            ("/maximumMicros", json!(1)),
            ("/expiresAt", json!(1032)),
            ("/issuedAt", json!(1002)),
            ("/podUid", json!("other")),
            ("/attempt", json!("b")),
            ("/grantRevision", json!(5)),
            ("/healthEvidence", json!("wrong")),
            ("/authorityDigest", json!("wrong")),
            ("/policyRevision", json!(26)),
            ("/runId", json!("run-other")),
        ] {
            let mut other = statement.clone();
            *other.pointer_mut(pointer).unwrap() = value;
            publish(&cfg, &signer(), &other)?;
            assert_eq!(call(s, &cfg, &a)?.0, 403, "{pointer}");
        }
        let mut other = statement.clone();
        other["exception"] = json!(true);
        publish(&cfg, &signer(), &other)?;
        assert_eq!(call(s, &cfg, &a)?.0, 403);
        let read = s.get("read")?;
        for (pointer, value) in [
            ("/target/warehouse", json!("East")),
            ("/action", json!("inventory.reserve@1")),
            ("/target/order", json!("R-18")),
            ("/arguments/quantity", json!(2)),
            ("/arguments/sku", json!("other")),
            ("/purpose/revision", json!(2)),
        ] {
            let mut p = json!(read.proposal);
            *p.pointer_mut(pointer).unwrap() = value;
            assert!(!cfg.eligible(&serde_json::from_value(p)?));
        }
        assert!(s.sources("a")?.is_empty());
        Ok(())
    })?;
    publish(&cfg, &signer(), &statement)?;
    db.write(SHOP, 1006, |s| {
        assert_eq!(call(s, &cfg, &a)?.0, 403, "expired proof");
        assert!(s.sources("a")?.is_empty());
        Ok(())
    })
}

#[test]
fn missing_sources_incidents_or_loss_of_authority_block_signed_decisions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg = config(dir.path());
    for fault in [
        "gap",
        "revocation",
        "hold",
        "incident",
        "risk",
        "assignment",
        "owner",
        "authority",
    ] {
        let (mut db, a, statement) = fixture(Path::new(":memory:"), &cfg)?;
        publish(&cfg, &signer(), &statement)?;
        db.write(SHOP, 1001, |s| {
            signal(s, &a, 1, "workerHealthy")?;
            cfg.verify(s, &a, &s.get("run")?, &s.get("read")?)?;
            match fault {
                "gap" => signal(s, &a, 2, "sourceLost")?,
                "revocation" => {
                    s.a.oversight.clear();
                }
                "hold" => s.event(
                    "oversight",
                    json!({"attempt":"a","action":"held","episode":"one"}),
                )?,
                "incident" => s.event("oversight", json!({"attempt":"a","action":"finding"}))?,
                "risk" => signal(s, &a, 2, "resourceSpike")?,
                "assignment" => {
                    Queue::cancel(s.db, SHOP, "run")?;
                }
                "owner" => s.a.change_ownership(STOCK, "user/mira")?,
                "authority" => s.a.permit_warehouse(STOCK, "West", false, 28),
                _ => unreachable!(),
            }
            assert_eq!(call(s, &cfg, &a)?.0, 403, "{fault}");
            assert!(s.sources("a")?.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn enrollment_needs_a_separate_key_feed_owner_and_monitored_service() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("decisions.json");
    let feed = dir.path().join("proofs.json");
    let key = hex::encode(signer().verifying_key().as_bytes());
    let settings = json!({
        "tenant": SHOP, "profile":"trusted-http","database":"site.db","tlsConfig":"tls.json",
        "evidence":feed,
        "oversight":{"route":"critical-on-call","supervisors":[
            {"id":WATCH,"owner":"user/mira","revision":format!("sha256:{}","1".repeat(64))}]},
        "stockReview":{"reviewer":SERVICE,"owner":"user/sam","publicKey":key,"decisionsFile":"decisions.json"}
    });
    let check = |raw: Value| -> Result<()> {
        let mut cfg: Settings = serde_json::from_value(raw)?;
        cfg.validate_stock_review(dir.path())
    };
    std::fs::write(&feed, "{}")?;
    assert!(check(settings.clone()).is_err());
    std::fs::write(&path, "{}")?;
    check(settings.clone())?;
    for (pointer, value) in [
        ("/profile", json!("management")),
        ("/tenant", json!("other")),
        ("/oversight", Value::Null),
        ("/oversight/supervisors/0/id", json!("agent/watch")),
        ("/stockReview/reviewer", json!(WATCH)),
        ("/stockReview/owner", json!("user/unknown")),
        ("/stockReview/owner", json!("user/ana-secondary")),
        ("/stockReview/publicKey", json!("00".repeat(32))),
        ("/stockReview/decisionsFile", json!("./proofs.json")),
    ] {
        let mut changed = settings.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(check(changed).is_err(), "{pointer}");
    }
    for field in ["auditKey", "retirementKey", "departureKey"] {
        let mut changed = settings.clone();
        changed[field] = json!(key);
        assert!(check(changed).is_err(), "{field}");
    }
    for bad in [r#"{"a":{},"a":{}}"#, "[]", ""] {
        std::fs::write(&path, bad)?;
        assert!(check(settings.clone()).is_err());
    }
    std::fs::write(&path, format!("{{}}{}", " ".repeat(131_071)))?;
    assert!(check(settings.clone()).is_err());
    let mut off = settings;
    off["stockReview"] = Value::Null;
    check(off)
}
