use super::*;
use crate::{
    contract::{CASES, verify_cases},
    domain::oversight::{Approved, Candidate, Record},
    inventory::Inventory,
    policy::Engine,
    rehearsal::proposal,
    runner::Queue,
};
use std::{
    path::Path,
    sync::{Arc, Barrier},
};

const SHOP: &str = "shop-8";
const CASES_17F: &str = include_str!("../../../contract/17-oversight-cases.json");

fn setup(path: &Path) -> Result<(Journal, Workload)> {
    let mut db = Journal::open(path)?;
    let f = &verify_cases(CASES)?["fixture"];
    let mut authority = Authority::fixture(f, Engine::Cel)?;
    let grant: Assignment = serde_json::from_value(
        json!({"tenant":SHOP,"id":"watch","revision":1,
        "supervisor":"service/watch","supervisorRevision":"image","kind":"service","owner":"user/mira","actor":SUPPORT,
        "mode":"contain","purpose":"test","route":"critical-on-call","bindingDigest":"a".repeat(64),"sources":["logs","monitoring","denials"],
        "fields":["marker","reason"],"permissions":["report","notify","pause","cancel"],"expiresAt":1000,
        "escalationSeconds":300,"rule":"denial_threshold"}),
    )?;
    let candidate = Candidate {
        assignment: grant,
        owner: "user/mira".into(),
        proposed_at: 0,
        deadline: 300,
        binding: "test".into(),
        nonce: "test".into(),
        reason_digest: "test".into(),
        basis: authority.oversight_basis(1)?,
        digest: "test".into(),
    };
    authority.oversight.insert(
        "service/watch".into(),
        Record {
            revision: 1,
            current: Some(Approved {
                proposal: candidate,
                reviewer: "user/lee".into(),
                approved_at: 0,
            }),
            ..Default::default()
        },
    );
    db.enroll(&authority)?;
    let a = db.write(SHOP, 0, |s| {
        ensure!(
            s.a.oversight_active(s.generation, s.now).count() == 1,
            "watcher missing"
        );
        let p = proposal(f)?;
        let mut op = s.propose("op", "user/ana", p, "a")?;
        let pin = op.digest.clone();
        ensure!(
            s.decide(&mut op, "user/lee", 1, &pin, "approve", true)?,
            "review"
        );
        let run = Queue::enqueue(
            s.db,
            SHOP,
            json!({"run":"support-41","generation":2,"attempt":"a","deadline":600,
            "placement":{"clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
            "image":format!("registry.test/job@sha256:{}","a".repeat(64)),
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}}),
            0,
        )?;
        let mut a: Workload = serde_json::from_value(run)?;
        a.pod_uid = Some("p".into());
        a.grant_revision = Some(1);
        Ok(a)
    })?;
    Ok((db, a))
}

fn signal(time: i64, seq: i64, transfer: &str) -> Signal {
    Signal {
        run: "support-41".into(),
        attempt: "a".into(),
        generation: 2,
        pod_uid: "p".into(),
        grant_revision: 1,
        event_id: format!("event-{seq}"),
        sequence: seq,
        occurred_at: time,
        source: "denials".into(),
        marker: "transferBlocked".into(),
        transfer_id: Some(transfer.into()),
    }
}

#[test]
fn all_pinned_denial_windows_count_distinct_current_transfers() -> Result<()> {
    let suite: Value = serde_json::from_str(CASES_17F)?;
    let cases = suite["detection"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for case in cases {
        let (mut db, a) = setup(Path::new(":memory:"))?;
        let mut first = None;
        let mut seq = 1;
        for row in case["denials"].as_array().unwrap() {
            let time = row[0].as_i64().unwrap();
            let mut event = signal(time, seq, row[1].as_str().unwrap());
            event.generation = row[2].as_i64().unwrap();
            if !event.matches(&a, time) {
                assert_ne!(event.generation, a.generation);
                continue;
            }
            seq += 1;
            db.write(SHOP, time, |s| {
                assert_eq!(s.ingest(&a, &event)?, "recorded");
                assert_eq!(s.ingest(&a, &event)?, "duplicate");
                if s.oversight_held("a")? {
                    first.get_or_insert(time);
                }
                assert!(!s.oversight_held("another")?);
                Ok(())
            })?;
        }
        assert_eq!(json!(first), case["firstHoldAt"], "{}", case["id"]);
        db.write(SHOP, 90, |s| {
            for action in ["held", "notify"] {
                let n = s.events(0)?["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["event"]["evidence"]["action"] == action)
                    .count();
                assert_eq!(n, usize::from(first.is_some()));
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn forged_stale_spike_and_gap_never_become_automatic_containment() -> Result<()> {
    let (mut db, a) = setup(Path::new(":memory:"))?;
    let mut e = signal(0, 1, "bogus");
    assert!(!e.matches(&a, 31));
    e.source = "logs".into();
    assert!(!e.matches(&a, 0));
    e.source = "monitoring".into();
    e.marker = "resourceSpike".into();
    e.transfer_id = None;
    assert!(e.matches(&a, 0));
    db.write(SHOP, 0, |s| {
        s.ingest(&a, &e)?;
        for i in 3..=6 {
            s.ingest(&a, &signal(0, i, &format!("sample-{i}")))?;
        }
        assert!(!s.coverage("a")? && !s.oversight_held("a")?);
        e.sequence = 7;
        e.event_id = "restored".into();
        e.marker = "resynchronized".into();
        s.ingest(&a, &e)?;
        s.ingest(&a, &signal(0, 8, "new"))?;
        assert!(s.coverage("a")? && !s.oversight_held("a")?);
        Ok(())
    })
}

#[test]
fn dispatch_and_hold_are_serialized_and_issued_work_can_still_settle() -> Result<()> {
    for order in ["hold", "issue", "race"] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let (mut db, a) = setup(&path)?;
        db.write(SHOP, 0, |s| {
            s.ingest(&a, &signal(0, 1, "x"))?;
            s.ingest(&a, &signal(0, 2, "y"))?;
            Ok(())
        })?;
        let hold = move |db: &mut Journal| {
            db.write(SHOP, 1, |s| {
                s.ingest(&a, &signal(1, 3, "z"))?;
                Ok(())
            })
        };
        let issue = |db: &mut Journal| {
            db.write(SHOP, 1, |s| {
                let mut op = s.get("op")?;
                let p = op.proposal.clone();
                s.claim(&mut op, &p, "a", Gate::Immediate)
            })
        };
        let issued = match order {
            "hold" => {
                hold(&mut db)?;
                let claimed = issue(&mut db)?;
                assert!(!claimed);
                claimed
            }
            "issue" => {
                let claimed = issue(&mut db)?;
                assert!(claimed);
                hold(&mut db)?;
                claimed
            }
            _ => {
                let mut other = Journal::open(&path)?;
                let gate = Arc::new(Barrier::new(2));
                let ready = gate.clone();
                let task = std::thread::spawn(move || {
                    ready.wait();
                    hold(&mut other)
                });
                gate.wait();
                let result = issue(&mut db)?;
                task.join().unwrap()?;
                result
            }
        };
        drop(db);
        let mut db = Journal::open(&path)?;
        assert!(!issue(&mut db)?);
        db.write(SHOP, 2, |s| {
            s.a.oversight.clear();
            assert!(s.oversight_held("a")?);
            let mut op = s.get("op")?;
            if issued {
                let provider = Inventory::open(&dir.path().join("inventory"))?;
                provider.fence(SHOP, "inventory/shop-8", 1)?;
                let receipt = provider.deliver(&op.order())?;
                assert!(s.receipt(&mut op, &receipt)?);
                assert!(s.receipt(&mut op, &receipt)?);
                assert_eq!(s.balance("op")?["spentMicros"], 42);
                assert_eq!(provider.counts(SHOP, "inventory/shop-8")?, (1, 0));
            }
            assert_eq!(s.balance("op")?["claims"], u8::from(issued));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn overdue_review_has_one_independent_alert_even_after_supervisor_withdrawal() -> Result<()> {
    let (mut db, a) = setup(Path::new(":memory:"))?;
    db.write(SHOP, 0, |s| {
        for i in 1..=3 {
            s.ingest(&a, &signal(0, i, &format!("denial-{i}")))?;
        }
        s.a.oversight.get_mut("service/watch").unwrap().current = None;
        Ok(())
    })?;
    for now in [299, 300, 500, 1001] {
        db.write(SHOP, now, |s| {
            s.escalate_oversight()?;
            let count = s.events(0)?["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"]["evidence"]["action"] == "reviewOverdue")
                .count();
            assert_eq!(count, usize::from(now >= 300));
            assert!(s.oversight_held("a")?);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn expiration_emits_one_change_notice_without_reauthorizing_a_supervisor() -> Result<()> {
    let (mut db, _) = setup(Path::new(":memory:"))?;
    for now in [999, 1000, 1100] {
        db.write(SHOP, now, |s| {
            s.escalate_oversight()?;
            let count = s.events(0)?["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"]["evidence"]["action"] == "expired")
                .count();
            assert_eq!(count, usize::from(now >= 1000));
            assert_eq!(
                s.a.oversight_for("service/watch", s.generation, now)
                    .is_none(),
                now >= 1000
            );
            Ok(())
        })?;
    }
    Ok(())
}
