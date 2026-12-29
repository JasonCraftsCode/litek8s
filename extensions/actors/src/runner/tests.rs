use super::queue::Event;
use super::*;
use rusqlite::Connection;
use serde_json::json;

pub(super) fn request() -> Value {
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
        grant_revision: 1,
        access: crate::pods::Access::FullControl,
    }
}

pub(super) fn ready(db: &Connection) -> Result<Assignment> {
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

pub(super) fn admitted_job(a: &Assignment) -> Value {
    let mut j = a.job();
    j["metadata"]["uid"] = json!("j");
    j["metadata"]["resourceVersion"] = json!("10");
    j["spec"]["selector"] = json!({"matchLabels":{"batch.kubernetes.io/controller-uid":"j"}});
    j
}

pub(super) fn admitted_pod(a: &Assignment) -> Value {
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

pub(super) fn signing_key(kid: &str) -> Result<(jsonwebtoken::EncodingKey, Value)> {
    use jsonwebtoken::{Algorithm, EncodingKey, jwk::Jwk};
    let key = EncodingKey::from_ec_pem(
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?
            .serialize_pem()
            .as_bytes(),
    )?;
    let mut jwk = serde_json::to_value(Jwk::from_encoding_key(&key, Algorithm::ES256)?)?;
    jwk["kid"] = json!(kid);
    Ok((key, json!({"keys":[jwk]})))
}

#[test]
fn gateway_binds_projection_then_consumes_one_request() -> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let db = Connection::open_in_memory()?;
    let a = ready(&db)?;
    let (cluster, cluster_keys) = signing_key("cluster")?;
    let (signer, keys) = signing_key("bridge")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("cluster".into());
    // Match litek8s sa_token::claims and egress::bind_claims. The
    // production signer omits typ and binds the Pod to its node.
    header.typ = None;
    let token = json!({
        "iss":"https://kubernetes.default.svc.cluster.local","aud":[AUDIENCE],"nbf":1000,"iat":1000,"exp":1600,
        "sub":"system:serviceaccount:actors-jobs:agent-a",
        "jti":"12345678-1234-5678-9123-456789012345",
        "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":"agent-a","uid":"sa"},
            "pod":{"name":"agent-a-123","uid":"p"},"node":{"name":"worker","uid":"node-1"}},
        "litek8s.dev":{"route":"inventory","run":"run-1","attempt":"a","jobUid":"j"}
    });
    let body = json!({"attempt":"a","proposal":{"quantity":3},"operationId":"op41"});
    let sign = |token: &Value| -> Result<_> {
        gateway::sign(
            &a,
            &encode(&header, token, &cluster)?,
            &cluster_keys,
            &signer,
            "bridge",
            "POST",
            &body,
            1003,
        )
    };
    for (ptr, value) in [
        ("/aud", json!([AUDIENCE, "other"])),
        ("/iss", json!("another")),
        ("/exp", json!(1003)),
        ("/kubernetes.io/pod/uid", json!("another")),
        ("/kubernetes.io/node/name", json!("another")),
        ("/exp", json!(1601)),
        ("/kubernetes.io/serviceaccount/uid", json!("another")),
        ("/litek8s.dev/route", json!("other")),
        ("/litek8s.dev/jobUid", json!("other")),
        ("/litek8s.dev/run", json!("other")),
    ] {
        let mut invalid = token.clone();
        *invalid.pointer_mut(ptr).unwrap() = value;
        assert!(sign(&invalid).is_err(), "{ptr}");
    }
    let pending_db = Connection::open_in_memory()?;
    let pending = queue(&pending_db)?;
    let registered = send(&pending_db, &pending, register(), 1000)?;
    send(&pending_db, &registered, Event::Starting, 1001)?;
    let projection = encode(&header, &token, &cluster)?;
    let proof = gateway::attest(
        "tenant",
        &a.placement,
        "a",
        &projection,
        &cluster_keys,
        &signer,
        "bridge",
        1003,
    )?;
    assert!(!proof.contains(&projection));
    assert!(gateway::readiness(&pending_db, "tenant", "a", &proof, &keys, 1004)?.is_none());
    assert!(Queue::ready(&pending_db, "tenant", "a", 1004).is_err());
    assert_eq!(
        gateway::readiness(&db, "tenant", "a", &proof, &keys, 1004)?,
        Some(a.clone())
    );
    assert!(gateway::readiness(&db, "tenant", "a", &projection, &cluster_keys, 1004).is_err());
    assert!(gateway::readiness(&db, "foreign", "a", &proof, &keys, 1004).is_err());
    assert!(gateway::readiness(&db, "tenant", "a", &proof, &keys, 1013).is_err());
    let assertion = sign(&token)?;
    let check = |t: &str, k: &Value, method: &str, b: &Value, now: i64| {
        gateway::verify_binding(t, &assertion, k, method, b, now)
    };
    assert_eq!(check("tenant", &keys, "POST", &body, 1004)?, a);
    let mut changed = body.clone();
    changed["proposal"]["quantity"] = json!(4);
    assert!(check("tenant", &keys, "POST", &changed, 1004).is_err());
    assert!(check("tenant", &keys, "GET", &body, 1004).is_err());
    assert!(check("tenant", &keys, "POST", &body, 1013).is_err());
    assert!(check("tenant", &cluster_keys, "POST", &body, 1004).is_err());
    assert!(check("other", &keys, "POST", &body, 1004).is_err());
    let verify =
        |assertion: &str| gateway::verify(&db, "tenant", assertion, &keys, "POST", &body, 1004);
    assert_eq!(verify(&assertion)?, a);
    assert!(verify(&assertion).is_err());
    Queue::cancel(&db, "tenant", "run-1")?;
    assert!(verify(&sign(&token)?).is_err());
    Ok(())
}

use super::reconcile::Site;
use http::Method;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

struct Fixture {
    db: Connection,
    clock: Cell<i64>,
    objects: RefCell<HashMap<String, Value>>,
    pods: RefCell<Vec<Value>>,
    lose_reply: Cell<bool>,
    guard: Cell<bool>,
    management: Cell<bool>,
    cleanup: Cell<bool>,
    withdraw_on_delete: Cell<bool>,
    bad_permission: Cell<&'static str>,
}

const NS: &str = "/api/v1/namespaces/actors-jobs";
const JOB: &str = "/apis/batch/v1/namespaces/actors-jobs/jobs/agent-a";

impl Fixture {
    fn new() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        let a = queue(&db)?;
        let cluster = json!({"metadata":{"name":"kube-system","uid":"cluster-1"}});
        let ns = json!({"metadata":{"name":"actors-jobs","uid":"ns-1","annotations":{
            "litek8s.dev/trusted-agent-image":a.placement.image,"litek8s.dev/trusted-agent-route":"inventory",
            "litek8s.dev/trusted-agent-gateway":"agentgateway"
        }}});
        let objects = RefCell::new(HashMap::from([
            ("/api/v1/namespaces/kube-system".into(), cluster),
            (NS.into(), ns),
        ]));
        Ok(Self {
            db,
            clock: Cell::new(1001),
            objects,
            pods: RefCell::default(),
            lose_reply: Cell::new(false),
            guard: Cell::new(true),
            management: Cell::new(true),
            cleanup: Cell::new(true),
            withdraw_on_delete: Cell::new(false),
            bad_permission: Cell::new(""),
        })
    }
    fn current(&self) -> Result<Assignment> {
        Ok(serde_json::from_value(Queue::get(
            &self.db, "tenant", "run-1",
        )?)?)
    }
    async fn step(&self) -> Result<Assignment> {
        self.current()?.reconcile(self).await?;
        self.current()
    }
}

impl Site for Fixture {
    fn now(&self) -> i64 {
        self.clock.get()
    }
    async fn denials(&self, ns: &str) -> Result<()> {
        ensure!(
            ns == "actors-jobs" && self.bad_permission.get() != "probes",
            "negative probe allowed"
        );
        Ok(())
    }
    async fn management(&self, _: &Assignment) -> Result<management::Management> {
        let pods = self.pods.borrow();
        ensure!(
            self.management.get() && pods.len() <= 1,
            "management unavailable"
        );
        Ok(management::Management {
            pod: pods.first().cloned(),
            revision: pods.first().map(|_| 1),
            expiry: self.now() + MAX_LEASE,
            cleanup: self.cleanup.get(),
        })
    }
    async fn guard(&self, _: &Assignment, _: Option<&str>, _: &str) -> Result<i64> {
        ensure!(self.guard.get(), "no evidence");
        Ok(1010)
    }
    async fn report(&self, a: &Assignment, event: Event) -> Result<Assignment> {
        send(&self.db, a, event, self.now())
    }
    async fn kube(&self, method: Method, path: &str, mut body: Value) -> Result<Option<Value>> {
        let mut objects = self.objects.borrow_mut();
        match method {
            Method::POST if path.ends_with("/selfsubjectaccessreviews") => {
                let a = &body["spec"]["resourceAttributes"];
                let allowed = match a["resource"].as_str().unwrap() {
                    "namespaces" => a["name"] == "kube-system" || a["name"] == "actors-jobs",
                    "jobs" => {
                        a["namespace"] == "actors-jobs"
                            && matches!(
                                a["verb"].as_str().unwrap(),
                                "get" | "list" | "create" | "watch" | "patch" | "delete"
                            )
                    }
                    "serviceaccounts" => {
                        a["subresource"] == ""
                            && matches!(a["verb"].as_str().unwrap(), "create" | "get" | "delete")
                    }
                    _ => false,
                };
                let allowed = allowed ^ (a["resource"] == self.bad_permission.get());
                Ok(Some(json!({"status":{"allowed":allowed}})))
            }
            _ if path.contains("/pods") => panic!("direct Pod access"),
            Method::GET => Ok(objects.get(path).cloned()),
            Method::POST => {
                let key = format!("{path}/agent-a");
                assert!(!objects.contains_key(&key), "duplicate create");
                if body["kind"] == "Job" {
                    assert_eq!(body, self.current()?.job());
                    body = admitted_job(&self.current()?);
                } else {
                    body["metadata"]["uid"] = json!("sa");
                    body["metadata"]["resourceVersion"] = json!("9");
                }
                objects.insert(key, body.clone());
                ensure!(!self.lose_reply.replace(false), "lost create reply");
                Ok(Some(body))
            }
            Method::PATCH => {
                let job = objects.get_mut(path).unwrap();
                assert_eq!(body[0]["value"], job["metadata"]["uid"]);
                assert_eq!(body[1]["path"], "/metadata/resourceVersion");
                assert_eq!(body[1]["value"], job["metadata"]["resourceVersion"]);
                if body[2]["path"] == "/spec/suspend" {
                    assert_eq!(self.current()?.phase, Phase::Starting);
                    assert_eq!(job["spec"]["suspend"], true);
                    job["spec"]["suspend"] = json!(false);
                    job["spec"]["activeDeadlineSeconds"] = body[3]["value"].clone();
                } else {
                    assert_eq!(self.current()?.phase, Phase::Stopping);
                    job["metadata"]["finalizers"] = json!([]);
                    job["metadata"]["resourceVersion"] = json!("12");
                }
                Ok(Some(job.clone()))
            }
            Method::DELETE => {
                let o = objects.remove(path).unwrap();
                if self.withdraw_on_delete.get() {
                    self.management.set(false);
                }
                assert_eq!(body["propagationPolicy"], "Background");
                assert_eq!(body["preconditions"]["uid"], o["metadata"]["uid"]);
                assert_eq!(
                    body["preconditions"]["resourceVersion"],
                    o["metadata"]["resourceVersion"]
                );
                assert_eq!(self.current()?.phase, Phase::Stopping);
                Ok(Some(o))
            }
            _ => anyhow::bail!("unexpected verb"),
        }
    }
}

#[tokio::test]
async fn recover_create_delay_observation_fence_duplicates_and_confirm_destruction() -> Result<()> {
    let f = Fixture::new()?;
    f.lose_reply.set(true);
    assert!(f.step().await.is_err());
    assert_eq!(f.current()?.phase, Phase::Assigned);
    let a = f.step().await?;
    assert_eq!(a.phase, Phase::Registered);
    f.guard.set(false);
    assert!(f.step().await.is_err());
    assert_eq!(f.objects.borrow()[JOB]["spec"]["suspend"], true);
    f.guard.set(true);
    assert_eq!(f.step().await?.phase, Phase::Starting);
    assert_eq!(f.step().await?.phase, Phase::Starting);
    assert!(Queue::ready(&f.db, "tenant", "a", 1001).is_err());
    f.pods.borrow_mut().push(admitted_pod(&a));
    assert_eq!(f.step().await?.phase, Phase::Ready);
    let mut duplicate = admitted_pod(&a);
    duplicate["metadata"]["uid"] = json!("q");
    f.pods.borrow_mut().push(duplicate);
    assert!(f.step().await.is_err());
    assert_eq!(f.current()?.outcome, Some(Outcome::Fenced));
    assert!(f.step().await.is_err());
    assert!(f.objects.borrow().contains_key(JOB));
    f.pods.borrow_mut().pop();
    assert!(Queue::ready(&f.db, "tenant", "a", 1001).is_err());
    assert!(f.step().await.is_err());
    assert!(f.objects.borrow().contains_key(JOB));
    // No terminal status was possible here. Ordinary fenced cleanup
    // resumes only after the bounded observation window.
    f.clock.set(1001 + MAX_LEASE);
    assert_eq!(f.step().await?.phase, Phase::Stopping);
    f.guard.set(false);
    f.pods.borrow_mut().clear();
    assert!(f.step().await.is_err());
    assert_eq!(f.current()?.phase, Phase::Stopping);
    f.guard.set(true);
    assert_eq!(f.step().await?.phase, Phase::Cleaned);
    Ok(())
}

#[tokio::test]
async fn replacement_or_loss_of_trust_blocks_dispatch() -> Result<()> {
    for mutation in [
        "job",
        "account",
        "pod",
        "deleted",
        "approval",
        "guard",
        "namespace",
    ] {
        let f = Fixture::new()?;
        let a = f.step().await?;
        f.step().await?;
        f.pods.borrow_mut().push(admitted_pod(&a));
        assert_eq!(f.step().await?.phase, Phase::Ready);
        match mutation {
            "job" => {
                f.objects.borrow_mut().get_mut(JOB).unwrap()["metadata"]["uid"] =
                    json!("replacement")
            }
            "account" => {
                f.objects
                    .borrow_mut()
                    .get_mut(&format!("{NS}/serviceaccounts/agent-a"))
                    .unwrap()["metadata"]["uid"] = json!("replacement")
            }
            "pod" => f.pods.borrow_mut()[0]["metadata"]["uid"] = json!("replacement"),
            "deleted" => f.pods.borrow_mut().clear(),
            "approval" => {
                f.objects.borrow_mut().get_mut(NS).unwrap()["metadata"]["annotations"]["litek8s.dev/trusted-agent-image"] =
                    Value::Null
            }
            "guard" => f.guard.set(false),
            "namespace" => {
                f.objects.borrow_mut().get_mut(NS).unwrap()["metadata"]["uid"] =
                    json!("replacement")
            }
            _ => unreachable!(),
        }
        if mutation == "namespace" {
            assert!(f.step().await.is_err());
        } else {
            f.step().await?;
        }
        assert_eq!(f.current()?.outcome, Some(Outcome::Fenced), "{mutation}");
        assert!(Queue::ready(&f.db, "tenant", "a", 1001).is_err());
        if matches!(mutation, "job" | "account" | "namespace") {
            assert!(f.step().await.is_err());
            assert!(f.objects.borrow().contains_key(JOB));
        }
    }
    Ok(())
}

#[test]
fn worker_evidence_is_scoped_fresh_and_has_no_omitted_controls() -> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let db = Connection::open_in_memory()?;
    let a = ready(&db)?;
    let (signer, keys) = signing_key("host")?;
    let mut h = Header::new(Algorithm::ES256);
    h.kid = Some("host".into());
    let c = json!({
        "iss":"litek8s.dev/site-verifier","aud":["litek8s.dev/actors/runner"],"iat":1000,"nbf":1000,"exp":1030,
        "subject":{"tenant":a.tenant,"placement":a.placement,"attempt":a.attempt,"generation":a.generation,
            "templateDigest":a.template_digest,"jobUid":a.job_uid,"accountUid":a.account_uid,"podUid":"p"},
        "check":"running","runtime":"bundled-ipv4-crun","rbac":true,"singleServer":true,"workerGuard":true,
        "imageTrusted":true,"bridgeTls":true,"dnsRestricted":true,"noAlternateRoute":true,"gatewayBinding":true,
        "workloadIsolated":true
    });
    let check = |claims: &Value, now: i64| {
        client::guard(
            &a,
            Some("p"),
            "running",
            &encode(&h, claims, &signer)?,
            &keys,
            now,
        )
    };
    assert_eq!(check(&c, 1002)?, 1030);
    assert!(check(&c, 1030).is_err());
    for field in [
        "subject",
        "workerGuard",
        "imageTrusted",
        "noAlternateRoute",
        "gatewayBinding",
        "workloadIsolated",
    ] {
        let mut bad = c.clone();
        bad[field] = Value::Null;
        assert!(check(&bad, 1002).is_err());
    }
    Ok(())
}

#[test]
fn preflight_and_rotation_reject_ambiguous_or_private_key_sets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("keys.json");
    let (_, set) = signing_key("one")?;
    let check = |keys: Value| -> Result<Value> {
        std::fs::write(&path, keys.to_string())?;
        gateway::load_keys(&path)
    };
    assert_eq!(check(set.clone())?, set);
    let key = &set["keys"][0];
    assert!(check(json!({"keys":[key,key]})).is_err());
    for (field, value) in [
        ("alg", "HS256"),
        ("d", "private"),
        ("x", ""),
        ("kid", ""),
        ("use", "enc"),
    ] {
        let mut invalid = key.clone();
        invalid[field] = json!(value);
        assert!(check(json!({"keys":[key,invalid]})).is_err());
        assert!(check(json!({"keys":[invalid]})).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn scoped_access_reviews_block_missing_and_cumulative_permissions() -> Result<()> {
    for resource in [
        "jobs",
        "namespaces",
        "serviceaccounts",
        "pods",
        "rolebindings",
        "secrets",
        "probes",
    ] {
        let f = Fixture::new()?;
        f.bad_permission.set(resource);
        assert!(f.step().await.is_err(), "{resource}");
        assert!(!f.objects.borrow().contains_key(JOB));
        f.bad_permission.set("");
        f.step().await?;
        f.bad_permission.set(resource);
        assert!(f.step().await.is_err(), "{resource}");
        assert_eq!(f.objects.borrow()[JOB]["spec"]["suspend"], true);
    }
    Ok(())
}

#[tokio::test]
async fn withdrawal_fences_dispatch_and_blocks_queued_or_partial_cleanup() -> Result<()> {
    for stage in ["ready", "queued", "partial", "cleanup"] {
        let f = Fixture::new()?;
        let a = f.step().await?;
        f.step().await?;
        f.pods.borrow_mut().push(admitted_pod(&a));
        assert_eq!(f.step().await?.grant_revision, Some(1));
        if stage != "ready" {
            Queue::cancel(&f.db, "tenant", "run-1")?;
        }
        match stage {
            "ready" | "queued" => f.management.set(false),
            "partial" => f.withdraw_on_delete.set(true),
            "cleanup" => f.cleanup.set(false),
            _ => unreachable!(),
        }
        assert!(f.step().await.is_err());
        assert_eq!(f.current()?.phase, Phase::Stopping);
        assert!(Queue::ready(&f.db, "tenant", "a", 1001).is_err());
        assert!(f.step().await.is_err());
        let objects = f.objects.borrow();
        assert_eq!(
            objects[JOB]["metadata"]["finalizers"],
            a.job()["metadata"]["finalizers"]
        );
        assert_eq!(
            objects.contains_key(&format!("{NS}/serviceaccounts/agent-a")),
            stage != "partial"
        );
    }
    Ok(())
}

fn management_claims(a: &Assignment) -> Value {
    json!({
        "iss":"litek8s.dev/site-verifier","aud":["litek8s.dev/actors/runner"],"iat":1000,"nbf":1000,"exp":1010,
        "subject":{"tenant":a.tenant,"placement":a.placement,"attempt":a.attempt,"generation":a.generation,
            "templateDigest":a.template_digest,"jobUid":a.job_uid,"accountUid":a.account_uid,"podUid":null},
        "check":"management","runner":"system:serviceaccount:actors-system:litek8s-actors-runner",
        "controllerAuthorized":true,"exclusiveController":true,"noDirectPodAccess":true,"ownerAccepted":true,
        "checkedDenials":true,"revisionEnforced":true,"cleanupAuthorized":false,
        "pods":[{"pod":admitted_pod(a),"receipt":{"clusterUid":"cluster-1","namespaceUid":"ns-1",
        "namespace":"actors-jobs","name":"agent-a-123","uid":"p","controllerUid":"j","tenant":"tenant",
        "attempt":"a","revision":1,"access":"fullControl","verbs":["get","list","watch","patch","update","delete"]}}]
    })
}

#[tokio::test]
async fn early_exit_or_cancellation_can_bind_only_for_verified_cleanup() -> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let (signer, keys) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    for cancelled in [false, true] {
        let f = Fixture::new()?;
        f.step().await?;
        let starting = f.step().await?;
        assert_eq!(starting.phase, Phase::Starting);
        let mut proof = management_claims(&starting);
        let pod = &mut proof["pods"][0]["pod"];
        if !cancelled {
            pod["status"] = json!({"phase":"Failed","containerStatuses":[{"name":"agent","state":{"terminated":{"exitCode":1}}}]});
        }
        f.pods.borrow_mut().push(pod.clone());
        let bind = |value: &Value, now: i64| -> Result<Option<Assignment>> {
            let jwt = encode(&header, value, &signer)?;
            Queue::bind_stopping(&f.db, "tenant", "a", &jwt, &keys, now)
        };
        proof["stoppingRevision"] = json!(starting.revision);
        assert!(bind(&proof, 1001)?.is_none());
        if cancelled {
            Queue::cancel(&f.db, "tenant", "run-1")?;
        } else {
            f.step().await?;
        }
        let stopped = f.current()?;
        assert_eq!(stopped.phase, Phase::Stopping);
        assert_eq!(
            stopped.outcome,
            Some(if cancelled {
                Outcome::Cancelled
            } else {
                Outcome::Failed
            })
        );
        assert!(stopped.pod_uid.is_none());
        assert!(bind(&proof, 1001)?.is_none());
        proof["stoppingRevision"] = json!(stopped.revision);
        assert!(bind(&proof, 1010)?.is_none());
        for (ptr, value) in [
            ("/cleanupAuthorized", json!(true)),
            ("/pods/0/receipt/revision", json!(3)),
            ("/pods/0/receipt/access", json!("readOnly")),
            ("/pods/0/receipt/uid", json!("replacement")),
            ("/pods/0/pod/spec/serviceAccountName", json!("other")),
            ("/pods/0/pod/metadata/ownerReferences/0/uid", json!("other")),
            ("/pods", json!([])),
            ("/pods", json!([proof["pods"][0], proof["pods"][0]])),
        ] {
            let mut bad = proof.clone();
            *bad.pointer_mut(ptr).unwrap() = value;
            assert!(bind(&bad, 1001)?.is_none(), "{ptr}");
        }
        assert_eq!(f.current()?, stopped);
        let bound = bind(&proof, 1001)?.context("cleanup binding")?;
        assert_eq!(bound.phase, Phase::Stopping);
        assert_eq!(bound.valid_until, 0);
        assert_eq!(bound.outcome, stopped.outcome);
        assert_eq!(bound.pod_uid.as_deref(), Some("p"));
        assert_eq!(bound.grant_revision, Some(1));
        assert!(bind(&proof, 1001)?.is_none());
        assert!(send(&f.db, &bound, running("p"), 1001).is_err());
        assert!(Queue::ready(&f.db, "tenant", "a", 1001).is_err());
        f.cleanup.set(false);
        assert!(f.step().await.is_err());
        assert!(f.objects.borrow().contains_key(JOB));
        f.cleanup.set(true);
        f.step().await?;
        assert!(!f.objects.borrow().contains_key(JOB));
        f.pods.borrow_mut().clear();
        f.guard.set(false);
        assert!(f.step().await.is_err());
        f.guard.set(true);
        assert_eq!(f.step().await?.phase, Phase::Cleaned);
    }
    Ok(())
}

#[tokio::test]
async fn stale_running_or_missing_feed_fences_then_recovers_only_a_verified_prior_exit()
-> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let (signer, keys) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    for gap in [false, true] {
        let f = Fixture::new()?;
        let registered = f.step().await?;
        f.step().await?;
        f.pods.borrow_mut().push(admitted_pod(&registered));
        let ready = f.step().await?;
        assert_eq!(ready.phase, Phase::Ready);
        f.clock.set(1004);
        // The Job has completed before the signed Pod feed catches up.
        f.objects.borrow_mut().get_mut(JOB).unwrap()["status"] = json!({
            "completionTime":"1970-01-01T00:16:43Z","conditions":[{"status":"True","type":"Complete"}]});
        if gap {
            f.management.set(false);
            assert!(f.step().await.is_err());
            f.management.set(true);
        } else {
            f.step().await?;
        }
        let fence = f.current()?;
        assert_eq!(fence.outcome, Some(Outcome::Fenced));
        assert_eq!(fence.valid_until, 0);
        assert!(Queue::ready(&f.db, "tenant", "a", 1004).is_err());
        f.clock.set(1006);
        assert!(f.step().await.is_err());
        assert!(f.objects.borrow().contains_key(JOB));
        let mut proof = management_claims(&ready);
        let status = json!({"phase":"Succeeded","containerStatuses":[{"name":"agent",
            "state":{"terminated":{"exitCode":0,"finishedAt":"1970-01-01T00:16:43Z"}}}]});
        f.pods.borrow_mut()[0]["status"] = status.clone();
        proof["pods"][0]["pod"]["status"] = status;
        proof["jobOutcome"] = json!("succeeded");
        assert!(
            verify_management(&ready, &encode(&header, &proof, &signer)?, &keys, 1004).is_err()
        );
        proof["stoppingRevision"] = json!(fence.revision);
        let accept = |value: &Value| -> Result<Option<Assignment>> {
            let token = encode(&header, value, &signer)?;
            Queue::reconcile_exit(&f.db, "tenant", "a", &token, &keys, 1006)
        };
        for (ptr, value) in [
            ("/stoppingRevision", json!(ready.revision)),
            ("/cleanupAuthorized", json!(true)),
            ("/jobOutcome", json!("failed")),
            ("/pods/0/receipt/access", json!("readOnly")),
            ("/pods/0/receipt/revision", json!(2)),
            (
                "/pods/0/pod/status/containerStatuses/0/state/terminated/exitCode",
                json!(1),
            ),
            (
                "/pods/0/pod/status/containerStatuses/0/state/terminated/finishedAt",
                json!("1970-01-01T00:16:45Z"),
            ),
            ("/pods/0/pod/metadata/uid", json!("different")),
        ] {
            let mut bad = proof.clone();
            *bad.pointer_mut(ptr).unwrap() = value;
            assert!(accept(&bad)?.is_none(), "{ptr}");
        }
        assert_eq!(f.current()?, fence);
        let resolved = accept(&proof)?.context("missing terminal proof")?;
        assert_eq!(resolved.phase, Phase::Stopping);
        assert_eq!(resolved.outcome, Some(Outcome::Succeeded));
        assert_eq!(resolved.valid_until, 0);
        assert!(accept(&proof)?.is_none());
        assert!(Queue::ready(&f.db, "tenant", "a", 1006).is_err());
        let old: i64 = f.db.query_row(
            "SELECT count(*) FROM attempt_events WHERE json_extract(record,'$.outcome')='fenced'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(old, 1, "preserve the original incident");
        f.cleanup.set(false);
        assert!(f.step().await.is_err());
        f.cleanup.set(true);
        f.step().await?;
        f.pods.borrow_mut().clear();
        f.guard.set(false);
        assert!(f.step().await.is_err());
        f.guard.set(true);
        let final_state = f.step().await?;
        assert_eq!(final_state.phase, Phase::Cleaned);
        assert_eq!(final_state.outcome, Some(Outcome::Succeeded));
    }
    Ok(())
}

#[test]
fn management_proof_requires_exact_live_grant_and_controller() -> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let db = Connection::open_in_memory()?;
    let a = ready(&db)?;
    let (signer, keys) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    let proof = management_claims(&a);
    let check = |value: &Value, now: i64| -> Result<()> {
        let jwt = encode(&header, value, &signer)?;
        verify_management(&a, &jwt, &keys, now)?;
        let snapshot = management::snapshot(&a, &jwt, &keys, now)?;
        assert_eq!(snapshot.revision, Some(1));
        Ok(())
    };
    check(&proof, 1003)?;
    assert!(check(&proof, 1010).is_err());
    for (ptr, value) in [
        ("/controllerAuthorized", json!(false)),
        ("/exclusiveController", json!(false)),
        ("/noDirectPodAccess", json!(false)),
        ("/revisionEnforced", json!(false)),
        ("/ownerAccepted", json!(false)),
        ("/checkedDenials", json!(false)),
        ("/pods/0/receipt/access", json!("readOnly")),
        ("/pods/0/receipt/revision", json!(2)),
        ("/pods/0/receipt/verbs", json!(["get", "list", "watch"])),
        ("/pods/0/receipt/verbs/4", json!("delete")),
        ("/pods/0/receipt/uid", json!("replacement")),
        ("/pods/0/pod/metadata/uid", json!("replacement")),
        ("/pods/0/receipt/controllerUid", json!("other")),
        ("/pods/0/receipt/namespaceUid", json!("other")),
        ("/subject/attempt", json!("other")),
        ("/pods", json!([])),
    ] {
        let mut bad = proof.clone();
        *bad.pointer_mut(ptr).unwrap() = value;
        assert!(check(&bad, 1003).is_err(), "{ptr}");
    }
    let mut changed = running("p");
    if let Event::Running { grant_revision, .. } = &mut changed {
        *grant_revision = 2;
    }
    assert_eq!(send(&db, &a, changed, 1003)?.outcome, Some(Outcome::Fenced));
    Ok(())
}

#[tokio::test]
async fn cancellation_before_activation_is_durable_and_cannot_be_inferred_from_api_absence()
-> Result<()> {
    for lost_reply in [false, true] {
        let fixture = Fixture::new()?;
        fixture.lose_reply.set(lost_reply);
        if lost_reply {
            assert!(fixture.step().await.is_err());
        } else {
            assert_eq!(fixture.step().await?.phase, Phase::Registered);
        }
        let old = fixture.current()?;
        Queue::cancel(&fixture.db, "tenant", "run-1")?;
        let stopped = fixture.current()?;
        assert!(stopped.activation_withheld);
        assert!(send(&fixture.db, &old, Event::Starting, 1001).is_err());
        fixture.guard.set(false);
        fixture.objects.borrow_mut().get_mut(JOB).unwrap()["spec"]["suspend"] = json!(false);
        assert!(fixture.step().await.is_err());
        {
            let mut objects = fixture.objects.borrow_mut();
            let job = objects.get_mut(JOB).unwrap();
            job["spec"]["suspend"] = json!(true);
            // Simulate a crash just after the finalizer patch.
            job["metadata"]["finalizers"] = json!([]);
        }
        assert_eq!(fixture.step().await?.phase, Phase::Stopping);
        assert_eq!(fixture.step().await?.phase, Phase::Cleaned);
    }
    let f = Fixture::new()?;
    f.step().await?;
    assert_eq!(f.step().await?.phase, Phase::Starting);
    Queue::cancel(&f.db, "tenant", "run-1")?;
    assert!(!f.current()?.activation_withheld);
    f.guard.set(false);
    f.objects.borrow_mut().remove(JOB);
    f.objects
        .borrow_mut()
        .remove(&format!("{NS}/serviceaccounts/agent-a"));
    assert!(f.step().await.is_err());
    assert_eq!(f.current()?.phase, Phase::Stopping);
    Ok(())
}

#[test]
fn coordinator_requires_fresh_paired_destruction_proofs_before_releasing_a_job() -> Result<()> {
    use jsonwebtoken::{Algorithm, Header, encode};
    let (signer, keys) = signing_key("site")?;
    let (_, rotated) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    let db = Connection::open_in_memory()?;
    let a = ready(&db)?;
    let stopped: Assignment = serde_json::from_value(Queue::cancel(&db, "tenant", "run-1")?)?;
    let mut empty = management_claims(&a);
    empty["pods"] = json!([]);
    empty["stoppingRevision"] = json!(stopped.revision);
    let mut gone = json!({"iss":"litek8s.dev/site-verifier","aud":["litek8s.dev/actors/runner"],
        "iat":1000,"nbf":1000,"exp":1010,"subject":empty["subject"],"check":"destroyed",
        "stopped":true,"workspaceRemoved":true});
    gone["subject"]["podUid"] = json!(a.pod_uid);
    let check = |snapshot: &Value, proof: &Value, key: &Value, now: i64| -> Result<()> {
        Queue::verify_cleanup(&db, "tenant", "a", now, || {
            Ok((
                key.clone(),
                json!({"a":{"management":encode(&header,snapshot,&signer)?,
                "destroyed":encode(&header,proof,&signer)?}}),
            ))
        })
    };
    assert!(
        Queue::verify_cleanup(&db, "tenant", "a", 1004, || anyhow::bail!(
            "feed unavailable"
        ))
        .is_err()
    );
    assert!(
        Queue::verify_cleanup(&db, "tenant", "a", 1004, || Ok((keys.clone(), json!({})))).is_err()
    );
    assert!(check(&empty, &gone, &rotated, 1004).is_err());
    assert!(check(&empty, &gone, &keys, 1010).is_err());
    for (ptr, value) in [
        ("/stoppingRevision", json!(a.revision)),
        ("/pods", management_claims(&a)["pods"].clone()),
        ("/cleanupAuthorized", json!(true)),
        ("/ownerAccepted", json!(false)),
    ] {
        let mut bad = empty.clone();
        *bad.pointer_mut(ptr).unwrap() = value;
        assert!(check(&bad, &gone, &keys, 1004).is_err(), "{ptr}");
    }
    for (ptr, value) in [
        ("/subject/podUid", json!("other")),
        ("/subject/jobUid", json!("other")),
        ("/stopped", json!(false)),
        ("/workspaceRemoved", json!(false)),
        ("/exp", json!(1009)),
    ] {
        let mut bad = gone.clone();
        *bad.pointer_mut(ptr).unwrap() = value;
        assert!(check(&empty, &bad, &keys, 1004).is_err(), "{ptr}");
    }
    assert_eq!(queue::load(&db, "tenant", "a")?, stopped);
    for claim in [&mut empty, &mut gone] {
        claim["iat"] = json!(1011);
        claim["nbf"] = json!(1011);
        claim["exp"] = json!(1021);
    }
    check(&empty, &gone, &keys, 1012)?;
    assert_eq!(
        send(&db, &stopped, Event::Cleaned, 1012)?.phase,
        Phase::Cleaned
    );
    assert!(check(&empty, &gone, &keys, 1013).is_err());
    Ok(())
}
