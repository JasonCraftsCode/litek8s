use super::queue::Event;
use super::*;
use rusqlite::Connection;
use serde_json::json;

fn request() -> Value {
    json!({"run":"run-1","attempt":"a","generation":1,"deadline":1600,
        "placement":{"clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
        "image":format!("registry.test/job@sha256:{}","a".repeat(64)),
        "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}})
}

fn queue(db: &Connection) -> Result<Assignment> {
    Queue::migrate(db)?;
    Ok(serde_json::from_value(Queue::enqueue(
        db,
        "tenant",
        request(),
        1000,
    )?)?)
}

fn send(db: &Connection, a: &Assignment, event: Event, now: i64) -> Result<Assignment> {
    Ok(serde_json::from_value(Queue::observe(
        db,
        &a.tenant,
        &a.attempt,
        serde_json::to_value(a.report(event, now))?,
        now,
    )?)?)
}

fn register() -> Event {
    Event::Registered {
        job_uid: "j".into(),
        account_uid: "sa".into(),
    }
}

fn running(pod: &str) -> Event {
    Event::Running {
        pod_uid: pod.into(),
        pod_name: "agent-a-123".into(),
        guard_expiry: 1100,
    }
}

fn ready(db: &Connection) -> Result<Assignment> {
    let a = queue(db)?;
    let a = send(db, &a, register(), 1000)?;
    let a = send(db, &a, Event::Starting, 1001)?;
    send(db, &a, running("p"), 1002)
}

#[test]
fn registration_cannot_be_skipped_or_replayed() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let a = queue(&db)?;
    assert!(send(&db, &a, Event::Starting, 1000).is_err());
    assert!(send(&db, &a, running("p"), 1000).is_err());
    let b = send(&db, &a, register(), 1000)?;
    assert!(send(&db, &a, register(), 1000).is_err());
    assert!(send(&db, &b, running("p"), 1000).is_err());
    assert!(Queue::ready(&db, "tenant", "a", 1000).is_err());
    let c = send(&db, &b, Event::Starting, 1001)?;
    assert!(Queue::ready(&db, "tenant", "a", 1001).is_err());
    let d = send(&db, &c, running("p"), 1002)?;
    assert_eq!(Queue::ready(&db, "tenant", "a", 1002)?, d);
    assert!(Queue::ready(&db, "other", "a", 1002).is_err());
    assert!(Queue::ready(&db, "tenant", "a", 1012).is_err());
    assert_eq!(
        send(&db, &d, running("another"), 1013)?.outcome,
        Some(Outcome::Fenced)
    );
    assert!(Queue::ready(&db, "tenant", "a", 1013).is_err());
    assert_eq!(Queue::assignments(&db, "tenant", 1013)?["cursor"], 5);
    Ok(())
}

#[test]
fn cancel_survives_restart_and_blocks_replacement_until_cleanup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal.db");
    let db = Connection::open(&path)?;
    let a = ready(&db)?;
    Queue::cancel(&db, "tenant", "run-1")?;
    drop(db);
    let db = Connection::open(&path)?;
    Queue::migrate(&db)?;
    assert!(Queue::ready(&db, "tenant", "a", 1003).is_err());
    assert!(send(&db, &a, running("p"), 1003).is_err());
    let mut next = request();
    next["attempt"] = json!("b");
    next["generation"] = json!(2);
    assert!(Queue::enqueue(&db, "tenant", next.clone(), 1003).is_err());
    let pending: Assignment = serde_json::from_value(Queue::get(&db, "tenant", "run-1")?)?;
    assert_eq!(pending.outcome, Some(Outcome::Cancelled));
    send(&db, &pending, Event::Cleaned, 1003)?;
    let mut stale = next.clone();
    stale["generation"] = json!(1);
    assert!(Queue::enqueue(&db, "tenant", stale, 1004).is_err());
    Queue::enqueue(&db, "tenant", next, 1004)?;
    assert_eq!(
        Queue::assignments(&db, "tenant", 1600)?["items"][0]["outcome"],
        "expired"
    );
    Ok(())
}

#[test]
fn placement_rejects_raw_pods_and_unpinned_inputs() -> Result<()> {
    let db = Connection::open_in_memory()?;
    Queue::migrate(&db)?;
    for (key, value) in [
        ("namespace", "default"),
        ("image", "registry.test/job:latest"),
        ("bridge", "127.0.0.1:9443"),
        ("account", "admin"),
    ] {
        let mut bad = request();
        bad["placement"][key] = json!(value);
        assert!(Queue::enqueue(&db, "tenant", bad, 1000).is_err());
    }
    let mut bad = request();
    bad["pod"] = json!({});
    assert!(Queue::enqueue(&db, "tenant", bad, 1000).is_err());
    Ok(())
}

fn admitted_job(a: &Assignment) -> Value {
    let mut j = a.job();
    j["metadata"]["uid"] = json!("j");
    j["metadata"]["resourceVersion"] = json!("10");
    j["spec"]["selector"] = json!({"matchLabels":{"batch.kubernetes.io/controller-uid":"j"}});
    j
}

fn admitted_pod(a: &Assignment) -> Value {
    let mut p = a.job()["spec"]["template"].take();
    let s = &mut p["spec"];
    s["priority"] = json!(0);
    s["preemptionPolicy"] = json!("PreemptLowerPriority");
    s["nodeName"] = json!(a.placement.node);
    s["nodeSelector"] = json!({"kubernetes.io/hostname":a.placement.node});
    s["serviceAccount"] = json!(a.name());
    p["metadata"]["namespace"] = json!(a.placement.namespace);
    p["metadata"]["uid"] = json!("p");
    p["metadata"]["name"] = json!("agent-a-123");
    p["metadata"]["ownerReferences"] = json!([{"kind":"Job","apiVersion":"batch/v1","uid":"j","name":"agent-a","controller":true}]);
    p["metadata"]["annotations"]["litek8s.dev/isolation"] = json!("untrusted");
    p["metadata"]["annotations"]["litek8s.dev/egress-endpoint"] = json!(a.placement.bridge);
    p["metadata"]["annotations"]["litek8s.dev/agentgateway-binding"] =
        json!(json!(["ns-1", "sa", "j", "run-1", "a"]).to_string());
    p["status"] =
        json!({"phase":"Running","containerStatuses":[{"name":"agent","state":{"running":{}}}]});
    p
}

#[test]
fn admission_and_pod_mutations_fail_closed() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let a = ready(&db)?;
    let j = admitted_job(&a);
    a.verify_job(&j, true)?;
    let p = admitted_pod(&a);
    a.verify_pod(&p)?;
    for (pointer, value) in [
        ("/spec/serviceAccountName", json!("other")),
        ("/spec/containers/0/image", json!("latest")),
        ("/spec/volumes", json!([])),
        ("/spec/containers/0/resources/limits/cpu", json!("1")),
        (
            "/spec/containers/0/securityContext/readOnlyRootFilesystem",
            json!(false),
        ),
    ] {
        let mut x = j.clone();
        *x["spec"]["template"].pointer_mut(pointer).unwrap() = value.clone();
        assert!(a.verify_job(&x, true).is_err());
        let mut y = p.clone();
        *y.pointer_mut(pointer).unwrap() = value;
        assert!(a.verify_pod(&y).is_err());
    }
    for key in ["command", "args", "env", "envFrom"] {
        let mut x = p.clone();
        x["spec"]["containers"][0][key] = json!(["foreign"]);
        assert!(a.verify_pod(&x).is_err());
    }
    for key in [
        "litek8s.dev/egress-endpoint",
        "litek8s.dev/agentgateway-binding",
        "litek8s.dev/isolation",
    ] {
        let mut x = p.clone();
        x["metadata"]["annotations"][key] = Value::Null;
        assert!(a.verify_pod(&x).is_err());
    }
    Ok(())
}
