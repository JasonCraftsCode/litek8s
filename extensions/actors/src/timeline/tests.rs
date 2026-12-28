use super::*;
use crate::{
    contract::{CASES, verify_cases},
    domain::{
        Authority,
        oversight::{Approved, Record},
    },
    policy::Engine,
    rehearsal::proposal,
    runner::{Assignment as Workload, Queue},
    store::{Gate, Journal, Site, oversight::Signal},
};
use ed25519_dalek::{Signer, SigningKey};

const TENANT: &str = "shop-8";
const WATCH: &str = "service/watch";
fn fixture_key() -> SigningKey {
    SigningKey::from_bytes(&[37; 32])
}
fn report(history: &Evidence) -> Result<Value> {
    reconstruct(history, TENANT, &fixture_key().verifying_key())
}

fn authorise(s: &mut Site<'_>, notify: bool) -> Result<()> {
    let mut permissions = vec!["report", "cancel", "pause"];
    if notify {
        permissions.push("notify")
    }
    let assignment = serde_json::from_value(
        json!({"tenant":TENANT,"id":digest(&("watch@1",TENANT,WATCH))?,
        "revision":1,"supervisor":WATCH,"supervisorRevision":"pinned","kind":"service","owner":"user/mira",
        "actor":SUPPORT,"mode":"contain","purpose":"preventUnauthorizedTransfers","route":"critical-on-call",
        "bindingDigest":notify.then(|| "a".repeat(64)),
        "sources":["logs","monitoring","denials"],"fields":["marker","reason"],"permissions":permissions,
        "expiresAt":900,"escalationSeconds":300,"rule":"blocked-transfers@1"}),
    )?;
    let mut p = Candidate {
        assignment,
        owner: "user/mira".into(),
        proposed_at: s.now,
        nonce: "nonce".into(),
        reason_digest: digest(&"test")?,
        deadline: 300,
        binding: "test".into(),
        basis: s.a.oversight_basis(s.generation)?,
        digest: String::new(),
    };
    p.digest = digest(&("oversight-proposal@1", &p))?;
    let pending = Record {
        pending: Some(p.clone()),
        ..Record::default()
    };
    let active = Record {
        revision: 1,
        current: Some(Approved {
            proposal: p,
            reviewer: "user/lee".into(),
            approved_at: s.now,
        }),
        ..Record::default()
    };
    s.event(
        "oversightChanged",
        json!({"supervisor":WATCH,"by":"user/mira","role":"owner","revision":0,
        "after":pending,"reasonCode":"proposed","explanation":"Inspect the scope."}),
    )?;
    s.event("oversightChanged",json!({"supervisor":WATCH,"by":"user/lee","role":"reviewer","revision":1,
        "before":pending,"after":active,"reasonCode":"approved","explanation":"Independent review."}))?;
    s.a.oversight.insert(WATCH.into(), active);
    Ok(())
}
fn attempt(s: &Site<'_>, id: &str) -> Result<Workload> {
    let mut a: Workload = serde_json::from_value(Queue::enqueue(
        s.db,
        TENANT,
        json!({
        "run":format!("support-{id}"),"generation":2,"attempt":id,"deadline":800,
        "placement":{"clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
            "image":format!("registry.test/job@sha256:{}","a".repeat(64)),
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}}),
        s.now,
    )?)?;
    a.pod_uid = Some(format!("pod-{id}"));
    a.grant_revision = Some(1);
    Ok(a)
}
fn observe(s: &Site<'_>, a: &Workload, seq: i64, source: &str, marker: &str) -> Result<()> {
    let signal = Signal {
        run: a.run.clone(),
        attempt: a.attempt.clone(),
        generation: a.generation,
        pod_uid: a.pod_uid.clone().unwrap(),
        grant_revision: 1,
        event_id: format!("event-{seq}"),
        sequence: seq,
        occurred_at: s.now,
        source: source.into(),
        marker: marker.into(),
        transfer_id: (source == "denials").then(|| format!("transfer-{seq}")),
    };
    ensure!(s.ingest(a, &signal)? == "recorded");
    Ok(())
}
fn hold(s: &Site<'_>, a: &Workload) -> Result<Value> {
    for seq in 1..=4 {
        observe(s, a, seq, "denials", "transferBlocked")?
    }
    let raw:String=s.db.query_row("SELECT payload FROM audit WHERE tenant=?1
        AND json_extract(payload,'$.evidence.action')='held' AND json_extract(payload,'$.evidence.attempt')=?2",
        [TENANT,&a.attempt],|r|r.get(0))?;
    Ok(serde_json::from_str::<Value>(&raw)?["evidence"].take())
}

fn fixture(notify: bool) -> Result<Evidence> {
    let mut journal = Journal::open(Path::new(":memory:"))?;
    let f = &verify_cases(CASES)?["fixture"];
    let a = Authority::fixture(f, Engine::Cel)?;
    journal.enroll(&a)?;
    journal.write(TENANT, 10, |s| {
        authorise(s, notify)?;
        let proposal = proposal(f)?;
        let mut op = s.propose("inventory-issue", "user/ana", proposal.clone(), "one")?;
        let pin = op.digest.clone();
        ensure!(s.decide(&mut op, "user/lee", 1, &pin, "approve", true)?);
        ensure!(s.claim(&mut op, &proposal, "one", Gate::Immediate)?);
        let first = attempt(s, "one")?;
        let second = attempt(s, "two")?;
        let third = attempt(s, "three")?;
        let mut a = hold(s, &first)?;
        let mut b = hold(s, &second)?;
        observe(s, &third, 2, "monitoring", "sourceLost")?;
        observe(s, &third, 3, "monitoring", "resynchronized")?;
        s.event(
            "oversight",
            json!({"action":"refused","requested":"cancel","by":WATCH,
            "reasonCode":"binding_changed","explanation":"NEVER EXPORT RAW TEXT"}),
        )?;
        a["action"] = json!("cancelRequested");
        a["by"] = json!(WATCH);
        a["unresolved"] = json!(1);
        s.event("oversight", a.clone())?;
        a["action"] = json!("cancelApplied");
        a["reasonCode"] = json!("cancel_authorized");
        s.event("oversight", a)?;
        b["action"] = json!("released");
        b["reasonCode"] = json!("false_positive");
        b["by"] = json!("user/lee");
        s.event("oversight", b)?;
        s.export_evidence(&fixture_key())
    })
}

// Re-sign intentionally inconsistent histories to test semantic validation
// independently of chain validation. Only disposable fixture keys are used.
fn sign(history: &mut Evidence) -> Result<()> {
    let mut previous = String::new();
    for (index, event) in history.events.iter_mut().enumerate() {
        event["previous"] = json!(previous);
        event["position"] = json!(index + 1);
        previous = digest(&event)?;
    }
    let cp = &mut history.checkpoint;
    cp.position = history.events.len() as u64;
    cp.digest = previous;
    cp.signature = hex::encode(fixture_key().sign(&cp.message()?).to_bytes());
    Ok(())
}
fn evidence<'a>(history: &'a mut Evidence, action: &str) -> &'a mut Value {
    let event = history
        .events
        .iter_mut()
        .find(|v| v["evidence"]["action"] == action)
        .unwrap();
    &mut event["evidence"]
}

#[test]
fn independent_override_skipped_alert_and_missing_receipt_are_preserved() -> Result<()> {
    let history = fixture(false)?;
    let view = report(&history)?;
    let holds = view["holds"].as_array().unwrap();
    assert_eq!(holds.len(), 2);
    let one = holds.iter().find(|h| h["attempt"] == "one").unwrap();
    assert_eq!(one["active"], true);
    assert_eq!(one["stop"], "applied");
    assert_eq!(one["verified"], false);
    let two = holds.iter().find(|h| h["attempt"] == "two").unwrap();
    assert_eq!(two["active"], false);
    assert_eq!(two["override"], "false_positive");
    assert_eq!(view["unresolved"][0]["reasonCode"], "receipt_missing");
    assert_eq!(view["gaps"][0]["resynchronized"], true);
    assert_eq!(view["complete"], false);
    assert!(!view.to_string().contains("NEVER EXPORT"));
    for reason in ["notify_not_granted", "grouped_repeat", "binding_changed"] {
        assert!(
            view["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["reasonCode"] == reason)
        );
    }
    Ok(())
}

#[test]
fn stop_requires_matching_cleanup_and_queued_notification_does_not_prove_delivery() -> Result<()> {
    let mut history = fixture(true)?;
    let mut verified = evidence(&mut history, "held").clone();
    verified["action"] = json!("stopVerified");
    verified["by"] = json!("service/verifier");
    verified["reasonCode"] = json!("destruction_verified");
    let observed = json!({"tenant":TENANT,"at":20,"kind":"observed","evidence":{"attempt":"one","phase":"cleaned","pod":"wrong"}});
    history.events.push(json!({"tenant":TENANT,"at":19,"kind":"oversightChanged","evidence":{
        "supervisor":WATCH,"by":"user/mira","revision":2,"reasonCode":"revoked","explanation":"Access stopped."}}));
    history.events.push(observed);
    history
        .events
        .push(json!({"tenant":TENANT,"at":20,"kind":"oversight","evidence":verified}));
    sign(&mut history)?;
    assert!(report(&history).is_err());
    let i = history.events.len() - 2;
    history.events[i]["evidence"]["pod"] = json!("pod-one");
    sign(&mut history)?;
    let view = report(&history)?;
    assert!(
        view["holds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["stop"] == "verified" && h["active"] == true)
    );
    assert_eq!(view["notifications"][0]["delivery"], "unverified");
    assert_eq!(view["notifications"][0]["humanAcknowledgment"], "unknown");
    assert_eq!(view["complete"], false);
    let mut released = evidence(&mut history, "held").clone();
    released["action"] = json!("released");
    released["reasonCode"] = json!("verified_cleanup");
    released["by"] = json!("user/lee");
    history
        .events
        .push(json!({"tenant":TENANT,"at":21,"kind":"oversight","evidence":released}));
    sign(&mut history)?;
    let view = report(&history)?;
    assert!(
        view["holds"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["active"] == false)
    );
    assert_eq!(view["unresolved"][0]["reasonCode"], "receipt_missing");
    Ok(())
}

#[test]
fn wrong_pin_forgery_and_even_signed_semantic_gaps_fail_closed() -> Result<()> {
    let history = fixture(false)?;
    assert!(reconstruct(&history, "other", &fixture_key().verifying_key()).is_err());
    assert!(
        reconstruct(
            &history,
            TENANT,
            &SigningKey::from_bytes(&[9; 32]).verifying_key()
        )
        .is_err()
    );
    let mut edited = history.clone();
    edited.events[0]["kind"] = json!("substitute");
    assert!(report(&edited).is_err());
    for (action, field, value) in [
        ("held", "reasonCode", Value::Null),
        ("held", "explanation", json!("")),
        ("held", "podUid", json!("reused-name")),
        ("observation", "cause", json!("0".repeat(64))),
        ("observation", "token", json!("secret")),
        ("decision", "count", json!(99)),
        ("released", "by", json!("user/mira")),
        ("cancelRequested", "episode", json!("a".repeat(64))),
    ] {
        let mut bad = history.clone();
        evidence(&mut bad, action)[field] = value;
        sign(&mut bad)?;
        assert!(report(&bad).is_err(), "{action} {field}");
    }
    let mut bad = history.clone();
    bad.events.retain(|e| e["evidence"]["action"] != "gap");
    sign(&mut bad)?;
    assert!(report(&bad).is_err());
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("evidence.json");
    let pin = hex::encode(fixture_key().verifying_key().to_bytes());
    std::fs::write(&path, serde_json::to_vec(&history)?)?;
    assert_eq!(read(&path, TENANT, &pin)?, report(&history)?);
    let ambiguous = serde_json::to_string(&history)?.replacen("{", "{\"events\":[],", 1);
    std::fs::write(&path, ambiguous)?;
    assert!(read(&path, TENANT, &pin).is_err());
    Ok(())
}

#[test]
fn late_review_alert_is_bound_to_the_original_deadline_and_episode() -> Result<()> {
    let mut journal = Journal::open(Path::new(":memory:"))?;
    let f = &verify_cases(CASES)?["fixture"];
    journal.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    let mut held = journal.write(TENANT, 10, |s| {
        authorise(s, true)?;
        let a = attempt(s, "one")?;
        hold(s, &a)
    })?;
    let due = number(&held, "reviewBy")?;
    let mut history = journal.write(TENANT, due, |s| {
        s.escalate_oversight()?;
        s.escalate_oversight()?;
        s.review_alert(held.clone(), true)?;
        held["action"] = json!("released");
        held["reasonCode"] = json!("false_positive");
        held["by"] = json!("user/lee");
        s.event("oversight", held)?;
        s.export_evidence(&fixture_key())
    })?;
    let view = report(&history)?;
    assert_eq!(view["holds"][0]["active"], false);
    assert_eq!(view["holds"][0]["escalated"], false);
    assert_eq!(
        view["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["action"] == "reviewOverdue")
            .count(),
        1
    );
    evidence(&mut history, "reviewOverdue")["reviewBy"] = json!(due - 1);
    sign(&mut history)?;
    assert!(report(&history).is_err());
    Ok(())
}
