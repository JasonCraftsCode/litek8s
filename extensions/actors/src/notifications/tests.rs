use super::admin::Change;
use super::delivery::{Callback, Outcome};
use super::ingress::{Event, State};
use super::*;
const OPS: &str = "runner-health";
const SEC: &str = "transfer-oversight";
const NODE: &str = "node-health";

fn event(publisher: &str, id: &str) -> Event {
    Event {
        kind: if publisher == "actors-shop-8" {
            "actors.alert"
        } else {
            "oversight.incident"
        }
        .into(),
        severity: "critical".into(),
        episode: id.into(),
        revision: 1,
        state: State::Open,
    }
}

fn change(s: &mut Sender, c: &str, change: Change, at: i64) -> Result<Value> {
    let preview = s.preview(c, &change, at)?;
    s.apply(
        c,
        "editor",
        &change,
        preview["review"].as_str().unwrap(),
        "reviewed",
        at,
    )
}

#[test]
fn every_paging_case_reaches_900_with_exact_delivery_times_and_contacts() -> Result<()> {
    let report = trial()?;
    assert_eq!(report["paging"].as_array().unwrap().len(), 6);
    Ok(())
}

#[test]
fn private_journal_rejects_other_stores_and_does_not_silently_recreate_state() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("other.db");
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE coordinator(secrets TEXT);")?;
    assert!(Sender::open(&path).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn preview_rollback_and_revocation_are_scoped_and_review_is_single_revision() -> Result<()> {
    let mut s = Sender::open(Path::new(":memory:"))?;
    let alter = Change::Preset {
        target: "operations/runner-secondary".into(),
    };
    let preview = s.preview(OPS, &alter, 0)?;
    assert!(!preview.to_string().contains("operations/"));
    assert!(s.preview(SEC, &alter, 0).is_err());
    assert!(
        s.preview(
            OPS,
            &Change::Preset {
                target: "operations/independent-pager".into()
            },
            0
        )
        .is_err()
    );
    assert!(s.claim(0)?.is_none());
    assert!(
        s.apply(OPS, "editor", &alter, "bad", "reviewed", 0)
            .is_err()
    );
    change(&mut s, OPS, alter, 0)?;
    assert!(
        s.apply(
            OPS,
            "editor",
            &Change::Preset {
                target: "operations/runner-secondary".into()
            },
            preview["review"].as_str().unwrap(),
            "reviewed",
            0
        )
        .is_err()
    );
    change(
        &mut s,
        OPS,
        Change::Exclude {
            target: "operations/runner-channel".into(),
            excluded: true,
        },
        0,
    )?;
    change(&mut s, OPS, Change::Rollback { revision: 1 }, 0)?;
    assert!(
        Active::load(&s.db, OPS, None)?
            .excluded
            .contains("operations/runner-channel")
    );
    assert_eq!(Active::load(&s.db, SEC, None)?.binding.revision, 1);
    assert_eq!(Active::load(&s.db, NODE, None)?.binding.revision, 1);
    s.test_contact(OPS, "editor", 0)?;
    assert_eq!(s.claim(0)?.unwrap().target, "test/runner-health");
    assert!(s.claim(900)?.is_none());
    Ok(())
}

#[test]
fn warning_upgrade_is_fresh_stale_resolution_and_closed_reopens_are_harmless() -> Result<()> {
    let mut s = Sender::open(Path::new(":memory:"))?;
    let p = "actors-shop-8";
    let mut ev = event(p, "same");
    ev.severity = "warning".into();
    assert!(s.event(p, &ev, 0).is_err());
    change(&mut s, OPS, Change::OfferWarning { enabled: true }, 0)?;
    let first = s.event(p, &ev, 0)?;
    let n = s.claim(0)?.unwrap();
    s.settle(&n, Outcome::Delivered, 0)?;
    s.acknowledge(
        OPS,
        "duty",
        first["deliveryRef"].as_str().unwrap(),
        1,
        "seen",
        0,
    )?;
    ev.severity = "critical".into();
    ev.revision = 2;
    let urgent = s.event(p, &ev, 14)?;
    assert_ne!(urgent, first);
    ev.revision = 1;
    ev.state = State::Resolved;
    s.event(p, &ev, 20)?;
    let n = s.claim(20)?.unwrap();
    assert_eq!(n.delivery_ref, urgent["deliveryRef"]);
    s.settle(&n, Outcome::Accepted, 20)?;
    ev.revision = 3;
    s.event(p, &ev, 25)?;
    ev.revision = 4;
    ev.state = State::Open;
    s.event(p, &ev, 26)?;
    assert!(s.claim(925)?.is_none());
    Ok(())
}

#[test]
fn restart_does_not_repeat_uncertain_paid_messages_and_callbacks_are_scoped() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("n.db");
    let mut s = Sender::open(&path)?;
    let p = "oversight-shop-8";
    s.event(p, &event(p, "incident"), 0)?;
    for _ in 0..2 {
        let n = s.claim(0)?.unwrap();
        s.settle(&n, Outcome::Accepted, 0)?;
    }
    let n = s.claim(120)?.unwrap();
    assert_eq!(n.channel, "sms");
    drop(s);
    let mut s = Sender::open(&path)?;
    assert!(s.claim(119).is_err());
    assert!(s.claim(121)?.is_none());
    let mut cb = Callback {
        id: n.id,
        provider_ref: n.provider_ref,
        event: "receipt".into(),
        outcome: Outcome::Delivered,
    };
    assert!(s.callback(OPS, &cb, 122).is_err());
    let good = std::mem::take(&mut cb.provider_ref);
    assert!(s.callback(SEC, &cb, 122).is_err());
    cb.provider_ref = good;
    s.callback(SEC, &cb, 123)?;
    assert!(s.callback(SEC, &cb, 123).is_err());
    assert_eq!(s.claim(300)?.unwrap().channel, "voice");
    Ok(())
}

fn cluster(start: &str, status: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"version":"4","receiver":"do-not-route",
        "alerts":[{"status":status,"labels":{"severity":"critical","alertname":"same","private":"secret-label"},
            "annotations":{"text":"secret-annotation"},"fingerprint":"same","startsAt":start,
            "generatorURL":"https://unauthorized.invalid"},
            {"status":"firing","startsAt":start,"fingerprint":"bad","labels":{"severity":"not-offered"}}]})).unwrap()
}

#[test]
fn shared_name_and_change_keep_sources_separate_and_cluster_works_while_actors_are_down()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sender.db");
    let mut s = Sender::open(&path)?;
    let batch = cluster("2026-10-19T10:00:00Z", "firing");
    assert!(s.batch("actors-shop-8", &batch, 0).is_err());
    assert!(
        s.event("cluster-west", &event("actors-shop-8", "same"), 0)
            .is_err()
    );
    assert!(
        s.event("actors-shop-8", &event("oversight-shop-8", "same"), 0)
            .is_err()
    );
    let node = s.batch("cluster-west", &batch, 0)?;
    assert_eq!(node["alerts"][1]["error"], "unbound");
    let sec = s.event("oversight-shop-8", &event("oversight-shop-8", "same"), 0)?;
    assert_ne!(sec, node["alerts"][0]);
    change(
        &mut s,
        OPS,
        Change::Replace {
            stage: "initial".into(),
            channel: "slack".into(),
            target: "operations/runner-secondary".into(),
        },
        0,
    )?;
    let ops = s.event("actors-shop-8", &event("actors-shop-8", "same"), 0)?;
    assert_ne!(ops, sec);
    let mut targets = BTreeSet::new();
    while let Some(n) = s.claim(0)? {
        assert!(!serde_json::to_string(&n)?.contains("secret"));
        targets.insert(n.target.clone());
        s.settle(&n, Outcome::Delivered, 0)?;
    }
    assert_eq!(
        targets,
        BTreeSet::from(
            [
                "infra/duty-inbox",
                "operations/runner-secondary",
                "security/duty-inbox",
                "security/private-channel"
            ]
            .map(str::to_owned)
        )
    );
    let reference = ops["deliveryRef"].as_str().unwrap();
    assert!(
        s.acknowledge(SEC, "security", reference, 1, "seen", 1)
            .is_err()
    );
    s.acknowledge(OPS, "ops", reference, 1, "seen", 1)?;
    drop(s);
    let mut s = Sender::open(&path)?;
    assert_eq!(s.batch("cluster-west", &batch, 90)?, node);
    let mut reminders = BTreeSet::new();
    while let Some(n) = s.claim(120)? {
        reminders.insert(n.target.clone());
        s.settle(&n, Outcome::Accepted, 120)?;
    }
    assert_eq!(
        reminders,
        BTreeSet::from(["infra/duty-mobile".into(), "security/duty-mobile".into()])
    );
    let new = s.batch(
        "cluster-west",
        &cluster("2026-10-21T10:00:00Z", "firing"),
        121,
    )?;
    assert_ne!(node, new);
    s.batch(
        "cluster-west",
        &cluster("2026-10-19T10:00:00Z", "resolved"),
        122,
    )?;
    s.batch("cluster-west", &batch, 123)?;
    let next = s.claim(123)?.unwrap();
    assert_eq!(next.delivery_ref, new["alerts"][0]["deliveryRef"]);
    assert!(s.claim(123)?.is_none());
    Ok(())
}

#[test]
fn ineligible_recipient_sms_quota_and_failed_channel_escalate_only_within_component() -> Result<()>
{
    let mut s = Sender::open(Path::new(":memory:"))?;
    let p = "oversight-shop-8";
    s.event(p, &event(p, "a"), 0)?;
    change(
        &mut s,
        SEC,
        Change::Exclude {
            target: "security/duty-inbox".into(),
            excluded: true,
        },
        0,
    )?;
    change(
        &mut s,
        SEC,
        Change::Quota {
            sms: 0,
            voice: 1,
            total: 10,
        },
        0,
    )?;
    let n = s.claim(0)?.unwrap();
    assert_eq!(n.channel, "slack");
    s.settle(&n, Outcome::Failed, 1)?;
    let voice = s.claim(1)?.unwrap();
    assert_eq!(voice.target, "security/duty-phone");
    s.settle(&voice, Outcome::Accepted, 1)?;
    assert!(s.claim(599)?.is_none());
    let backup = s.claim(600)?.unwrap();
    assert_eq!(backup.target, "security/backup-inbox");
    s.settle(&backup, Outcome::Delivered, 600)?;
    assert!(s.claim(600)?.is_none());
    assert_eq!(s.claim(900)?.unwrap().target, "security/independent-pager");
    assert!(s.claim(1800)?.is_none());
    assert!(
        s.db.query_row(
            "SELECT count(*) FROM audit WHERE entry LIKE '%publisher-budget-exhausted%'",
            [],
            |r| r.get::<_, i64>(0)
        )? >= 2
    );
    Ok(())
}

#[test]
fn retries_are_bounded_and_mute_expires_without_restarting_the_clock() -> Result<()> {
    let mut s = Sender::open(Path::new(":memory:"))?;
    let p = "actors-shop-8";
    s.event(p, &event(p, "a"), 0)?;
    for at in [0, 5, 20] {
        if at > 0 {
            assert!(s.claim(at - 1)?.is_none());
        }
        let n = s.claim(at)?.unwrap();
        assert_eq!(n.channel, "slack");
        s.settle(&n, Outcome::Retryable, at)?;
    }
    let n = s.claim(20)?.unwrap();
    assert_eq!(n.channel, "email");
    s.settle(&n, Outcome::Accepted, 20)?;
    assert!(s.preview(OPS, &Change::Mute { until: 0 - 1 }, 21).is_err());
    change(&mut s, OPS, Change::Mute { until: 400 }, 21)?;
    assert!(s.claim(300)?.is_none());
    assert_eq!(s.claim(600)?.unwrap().target, "operations/backup-inbox");
    change(&mut s, OPS, Change::Disable { disabled: true }, 610)?;
    assert!(s.event(p, &event(p, "after"), 611).is_err());
    assert!(s.claim(900)?.is_none());
    Ok(())
}

#[test]
fn replacement_preserves_pending_deadline_and_disable_cannot_replay_it() -> Result<()> {
    let mut s = Sender::open(Path::new(":memory:"))?;
    let p = "actors-shop-8";
    s.event(p, &event(p, "one"), 0)?;
    change(
        &mut s,
        OPS,
        Change::Preset {
            target: "operations/runner-secondary".into(),
        },
        2,
    )?;
    let n = s.claim(2)?.unwrap();
    assert_eq!(n.target, "operations/runner-secondary");
    s.settle(&n, Outcome::Accepted, 2)?;
    change(&mut s, OPS, Change::Rollback { revision: 1 }, 5)?;
    assert!(s.claim(119)?.is_none());
    let reminder = s.claim(120)?.unwrap();
    assert_eq!(reminder.channel, "email");
    s.settle(&reminder, Outcome::Accepted, 120)?;
    change(&mut s, OPS, Change::Disable { disabled: true }, 121)?;
    change(&mut s, OPS, Change::Disable { disabled: false }, 125)?;
    s.event(p, &event(p, "one"), 150)?;
    assert!(s.claim(900)?.is_none());
    s.event(p, &event(p, "two"), 901)?;
    assert_eq!(s.claim(901)?.unwrap().target, "operations/runner-channel");
    Ok(())
}

#[test]
fn implicated_primary_bypasses_every_channel_including_private_chat() -> Result<()> {
    let mut s = Sender::open(Path::new(":memory:"))?;
    let p = "oversight-shop-8";
    change(&mut s, SEC, Change::BypassPrimary { implicated: true }, 0)?;
    s.event(p, &event(p, "one"), 0)?;
    for target in ["security/backup-inbox", "security/backup-phone"] {
        let n = s.claim(0)?.unwrap();
        assert_eq!(n.target, target);
        s.settle(&n, Outcome::Accepted, 0)?;
    }
    assert!(s.claim(899)?.is_none());
    assert_eq!(s.claim(900)?.unwrap().target, "security/independent-pager");
    Ok(())
}
