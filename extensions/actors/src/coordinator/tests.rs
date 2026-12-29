//! Exercise the complete assignment and connector contract against the real
//! coordinator. Only the runner observations and signing identities are synthetic.
#[path = "../../tests/common/management.rs"]
mod management;
use super::*;
use crate::{
    inventory::Inventory,
    rehearsal::proposal,
    runner::{Assignment, gateway},
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};

fn key(kid: &str) -> Result<(EncodingKey, Value)> {
    let key = EncodingKey::from_ec_pem(
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?
            .serialize_pem()
            .as_bytes(),
    )?;
    let mut jwk = json!(Jwk::from_encoding_key(&key, Algorithm::ES256)?);
    jwk["kid"] = json!(kid);
    Ok((key, json!({"keys":[jwk]})))
}

fn call(c: &Coordinator, role: &str, path: &str, data: Value, expected: u16) -> Result<Value> {
    let subject = match role {
        "requester" => "user/ana",
        "reviewer" => "user/lee",
        "owner" => "user/mira",
        other => other,
    };
    let caller = Caller {
        tenant: "shop-8".into(),
        subject: subject.into(),
        role: role.into(),
        fresh: true,
    };
    let method = if data.is_null() { "GET" } else { "POST" };
    let (code, reply) = c.handle(caller, method, &format!("/v1alpha1/{path}"), data)?;
    ensure!(
        code == expected,
        "{role} {path} expected {expected}, got {code}: {reply}"
    );
    Ok(reply)
}

fn accept(c: &Coordinator) -> Result<()> {
    for actor in [SUPPORT, STOCK, INVENTORY] {
        let response = call(
            c,
            "operator",
            "actors",
            json!({"actor":actor,"requestKey":actor,"owner":"user/mira"}),
            202,
        )?;
        call(
            c,
            "owner",
            &format!("ownership/{}/accept", response["id"].as_str().unwrap()),
            json!({"revision":1}),
            200,
        )?;
    }
    Ok(())
}
fn approve(c: &Coordinator, o: &Value) -> Result<()> {
    call(
        c,
        "reviewer",
        &format!("requests/{}/decisions", o["operationId"].as_str().unwrap()),
        json!({"revision":o["revision"],"digest":o["digest"],"decision":"approve"}),
        200,
    )?;
    Ok(())
}

#[test]
fn launch_review_and_effect_review_are_not_interchangeable() -> Result<()> {
    reviewed_attempt(false)
}

#[test]
fn changed_pod_grant_fences_approved_work_even_if_old_proof_returns() -> Result<()> {
    reviewed_attempt(true)
}

fn reviewed_attempt(withdraw: bool) -> Result<()> {
    let trial = tempfile::tempdir()?;
    let root = trial.path();
    let (issuer, cluster) = key("cluster")?;
    let (signer, keys) = key("bridge")?;
    std::fs::write(root.join("gateway.json"), keys.to_string())?;
    let (verifier, verifier_keys) = key("verifier")?;
    std::fs::write(root.join("verifier.json"), verifier_keys.to_string())?;
    let evidence = root.join("proofs.json");
    std::fs::write(&evidence, "{}")?;
    let config = root.join("site.json");
    let placement = json!({"clusterUid":"x","namespace":"actors-jobs","namespaceUid":"n",
        "image":format!("example.test/worker@sha256:{}","c".repeat(64)),
        "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"});
    std::fs::write(
        &config,
        json!({"tenant":"shop-8","profile":"trusted-http","tlsConfig":"tls.json",
        "placement":placement,"gatewayKeys":"gateway.json","database":"journal.db",
        "verifierKeys":"verifier.json","evidence":"proofs.json"})
        .to_string(),
    )?;
    let open = || Coordinator::open(Settings::load(&config)?);
    let c = open()?;
    accept(&c)?;
    let p = proposal(&verify_cases(CASES)?["fixture"])?;
    let now = i64::try_from(identity::now()?)?;
    let launch = json!({"actor":SUPPORT,"actorVersion":1,"requestKey":"task-1","profile":"trusted","deadline":now+240,"proposal":p});
    let run = call(&c, "requester", "runs", launch.clone(), 202)?;
    let mut altered = launch;
    altered["proposal"]["arguments"]["quantity"] = json!(2);
    call(&c, "requester", "runs", altered, 409)?;
    assert_eq!(
        call(&c, "runner", "assignments", Value::Null, 200)?["items"],
        json!([])
    );
    approve(&c, &run)?;
    let a: Assignment =
        parse(call(&c, "runner", "assignments", Value::Null, 200)?["items"][0].clone())?;
    let reject_rollback = || -> Result<()> {
        let mut management = Settings::load(&config)?;
        management.profile = "management".into();
        management.placement = None;
        management.gateway_keys = None;
        management.verifier_keys = None;
        management.evidence = None;
        assert!(Coordinator::open(management).is_err());
        let mut changed = Settings::load(&config)?;
        changed.placement.as_mut().unwrap().namespace_uid = "replacement".into();
        assert!(Coordinator::open(changed).is_err());
        open()?;
        Ok(())
    };
    reject_rollback()?;
    let observe = |rev, event| {
        call(
            &c,
            "runner",
            &format!("attempts/{}/observations", a.attempt),
            json!({"revision":rev,"generation":1,"observedAt":identity::now()?,"event":event}),
            200,
        )
    };
    observe(
        1,
        json!({"type":"registered","jobUid":"job","accountUid":"sa"}),
    )?;
    observe(2, json!({"type":"starting"}))?;
    let name = format!("agent-{}", a.attempt);
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("cluster".into());
    let token = encode(
        &header,
        &json!({"iss":"https://kubernetes.default.svc.cluster.local",
        "aud":["litek8s.dev/agentgateway"],"nbf":now,"iat":now,"exp":now+600,
        "sub":format!("system:serviceaccount:actors-jobs:{name}"),
        "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":name,"uid":"sa"},"pod":{"uid":"p","name":"worker-pod"}},
        "litek8s.dev":{"attempt":a.attempt,"route":"inventory","run":a.run,"jobUid":"job"}}),
        &issuer,
    )?;
    let proof = gateway::attest(
        "shop-8",
        &a.placement,
        &a.attempt,
        &token,
        &cluster,
        &signer,
        "bridge",
        now,
    )?;
    let probe = format!("attempts/{}/readiness", a.attempt);
    call(&c, "gateway", &probe, json!({"projection":proof}), 503)?;
    let running = json!({"type":"running","podUid":"p","podName":"worker-pod","guardExpiry":now+10,
        "grantRevision":1,"access":"fullControl"});
    let mut assigned = call(&c, "runner", "assignments", Value::Null, 200)?["items"][0].clone();
    assigned["podName"] = json!("worker-pod");
    assigned["podUid"] = json!("p");
    // No operator proof yet. A runner report cannot mint the grant itself.
    call(
        &c,
        "runner",
        &format!("attempts/{}/observations", a.attempt),
        json!({"revision":3,"generation":1,"observedAt":identity::now()?,"event":running}),
        503,
    )?;
    let publish = |revision| -> Result<()> {
        std::fs::write(
            &evidence,
            management::signed_snapshot(&assigned, revision, now, &verifier)?.to_string(),
        )?;
        Ok(())
    };
    publish(1)?;
    observe(3, running)?;
    let a: Assignment = parse(call(
        &c,
        "gateway",
        &probe,
        json!({"projection":proof}),
        200,
    )?)?;
    let local = gateway::Projection::from_token(&a, &token, &cluster, now)?;
    let ready = |worker: Value| {
        c.handle_call(
            Caller {
                role: "gateway".into(),
                subject: "service/gateway".into(),
                tenant: "shop-8".into(),
                fresh: false,
            },
            "POST",
            &format!("/v1alpha1/{probe}"),
            json!({"worker":worker}),
            Source::Local(Some(gateway::Handoff::Readiness(&local))),
        )
    };
    assert_eq!(ready(json!({"kind":"ready","harness":"rig@1"}))?.0, 403);
    assert_eq!(
        ready(json!({"kind":"ready","harness":"inventory@1","proposal":p}))?.0,
        403
    );
    assert_eq!(
        ready(json!({"kind":"ready","harness":"inventory@1"}))?,
        (
            200,
            json!({"ready":true,"plan":{"run":a.run,"attempt":a.attempt,
        "generation":1,"deadline":a.deadline,"harness":"inventory@1","input":p}})
        )
    );
    let sign = |op: Option<&str>| -> Result<_> {
        let mut body = json!({"proposal":p,"attempt":a.attempt});
        if let Some(id) = op {
            body["operationId"] = json!(id);
        }
        body["assertion"] = json!(gateway::sign(
            &a,
            &token,
            &cluster,
            &signer,
            "bridge",
            "POST",
            &body,
            i64::try_from(identity::now()?)?
        )?);
        Ok(body)
    };
    let request = sign(None)?;
    let proposed = call(&c, "connector", "operations", request.clone(), 202)?;
    call(&c, "connector", "operations", request, 403)?;
    let repeated = call(&c, "connector", "operations", sign(None)?, 202)?;
    assert_eq!(proposed, repeated);
    let id = proposed["operationId"].as_str().unwrap();
    let claim = format!("operations/{id}/claim");
    let pending = call(&c, "connector", &claim, sign(Some(id))?, 202)?;
    assert!(pending.get("issued").is_none());
    approve(&c, &proposed)?;
    if withdraw {
        // The operator changed the grant after approval. A replay of the
        // previous signed projection cannot revive a stopped attempt.
        publish(2)?;
        call(&c, "connector", &claim, sign(Some(id))?, 503)?;
        publish(1)?;
        call(&c, "gateway", &probe, json!({"projection":proof}), 403)?;
        call(&c, "connector", &claim, sign(Some(id))?, 403)?;
        let run_view = call(
            &c,
            "requester",
            &format!("runs/{}", a.run),
            Value::Null,
            200,
        )?;
        assert_eq!(run_view["assignment"]["phase"], "stopping");
        assert!(run_view["assignment"].get("podName").is_none());
        assert_eq!(
            c.db.lock()
                .unwrap()
                .write("shop-8", now, |s| s.balance(id))?["claims"],
            0
        );
        return Ok(());
    }
    let issued = call(&c, "connector", &claim, sign(Some(id))?, 200)?;
    assert_eq!(issued["issued"], true);
    let store = Inventory::open(&root.join("provider"))?;
    store.deliver(&issued["order"])?;
    drop(c);
    let c = open()?;
    let duplicate = call(&c, "connector", &claim, sign(Some(id))?, 202)?;
    assert_eq!(duplicate["status"], "unknown");
    assert!(duplicate.get("order").is_none());
    let close = call(
        &c,
        "recovery",
        &format!("operations/{id}/close"),
        json!({"revision":duplicate["revision"]}),
        200,
    )?;
    let receipt = store.close(&close["order"])?;
    for _ in 0..2 {
        let done = call(
            &c,
            "connector",
            &format!("operations/{id}/receipts"),
            receipt.clone(),
            200,
        )?;
        assert_eq!(done["status"], "completed");
    }
    let balance =
        c.db.lock()
            .unwrap()
            .write("shop-8", now, |s| s.balance(id))?;
    assert_eq!(balance["spentMicros"], 42);
    assert_eq!(balance["claims"], 1);
    let details = call(
        &c,
        "requester",
        &format!("operations/{id}"),
        Value::Null,
        200,
    )?;
    assert_eq!(details["balances"], balance);
    assert_eq!(details["cumulative"]["committedOrHeldUnits"], 3);
    assert_eq!(details["cumulative"]["spentOrHeldMicros"], 42);
    assert_eq!(details["receipts"].as_array().unwrap().len(), 1);
    assert_eq!(details["receipts"][0]["receiptId"], receipt["receiptId"]);
    assert_eq!(store.counts("shop-8", "inventory/shop-8")?, (1, 0));
    let revoke = call(&c, "owner", "integrations", Value::Null, 200)?;
    assert_eq!(revoke["owners"][SUPPORT], "user/mira");
    call(
        &c,
        "operator",
        "actors/support/changes",
        json!({"revision":4,"change":"revoke"}),
        200,
    )?;
    call(&c, "connector", &claim, sign(Some(id))?, 403)?;
    assert_eq!(
        call(&c, "runner", "assignments", Value::Null, 200)?["items"][0]["phase"],
        "stopping"
    );
    reject_rollback()?;
    Ok(())
}

#[test]
fn sponsorship_rechecks_the_ordinary_denial_and_cannot_count_as_a_vote() -> Result<()> {
    let c = Coordinator::management(Path::new(":memory:"), "shop-8")?;
    accept(&c)?;
    let mut p = proposal(&verify_cases(CASES)?["fixture"])?;
    p.target.warehouse = "East".into();
    let east = call(&c, "requester", "operations", json!(p), 403)?;
    assert_eq!(east["mayRequestException"], true);
    let decision =
        json!({"revision":east["revision"],"digest":east["digest"],"decision":"sponsor"});
    let path = format!(
        "/v1alpha1/requests/{}/decisions",
        east["requestId"].as_str().unwrap()
    );
    let pat = |fresh| Caller {
        tenant: "shop-8".into(),
        role: "reviewer".into(),
        subject: "user/pat".into(),
        fresh,
    };
    assert_eq!(
        c.handle(pat(false), "POST", &path, decision.clone())?.0,
        403
    );
    assert_eq!(
        c.handle(pat(true), "GET", "/v1alpha1/requests", json!({}))?
            .1["items"][0]["digest"],
        east["digest"]
    );
    assert_eq!(
        call(&c, "reviewer", "requests", Value::Null, 200)?["items"],
        json!([])
    );
    let mut stale = decision.clone();
    stale["revision"] = json!(2);
    assert_eq!(c.handle(pat(true), "POST", &path, stale)?.0, 409);
    let (code, sponsored) = c.handle(pat(true), "POST", &path, decision.clone())?;
    assert_eq!(code, 200);
    assert_ne!(sponsored["digest"], east["digest"]);
    assert_eq!(sponsored["status"], "pending");
    assert_eq!(sponsored["intent"]["exception"]["sponsor"], "user/pat");
    assert_eq!(sponsored["ordinaryDecision"]["decision"], "deny");
    assert_eq!(c.handle(pat(true), "POST", &path, decision)?.0, 403);
    let vote =
        json!({"revision":sponsored["revision"],"digest":sponsored["digest"],"decision":"approve"});
    assert_eq!(c.handle(pat(true), "POST", &path, vote)?.0, 403);
    approve(&c, &sponsored)?;

    p.request_key = "another".into();
    let blocked = call(&c, "requester", "operations", json!(p), 403)?;
    let path = format!(
        "/v1alpha1/requests/{}/decisions",
        blocked["requestId"].as_str().unwrap()
    );
    c.db.lock()
        .unwrap()
        .write("shop-8", i64::try_from(identity::now()?)?, |s| {
            s.a.restrictions.insert("East".into());
            Ok(())
        })?;
    let decision =
        json!({"revision":blocked["revision"],"digest":blocked["digest"],"decision":"sponsor"});
    assert_eq!(c.handle(pat(true), "POST", &path, decision)?.0, 403);
    Ok(())
}

#[test]
fn retired_or_fenced_enrollment_never_reaches_the_identity_store() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("site.json");
    let key = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[33; 32])
            .verifying_key()
            .to_bytes(),
    );
    let mut site = json!({"tenant":"shop-8","profile":"management","database":"db","tlsConfig":"unused","retirementKey":key});
    std::fs::write(&file, site.to_string())?;
    let coordinator = Coordinator::open(Settings::load(&file)?)?;
    assert_eq!(coordinator.cfg.integrations()["retirementEnabled"], true);
    let now = identity::now()?;
    assert!(coordinator.enrollment("shop-8", now, || Ok(true))?);
    assert!(
        coordinator
            .enrollment("other", now, || -> Result<()> {
                panic!("foreign enrollment")
            })
            .is_err()
    );
    let conn = rusqlite::Connection::open(dir.path().join("db"))?;
    conn.execute("UPDATE sites SET locked=1 WHERE tenant='shop-8'", [])?;
    assert!(
        coordinator
            .enrollment("shop-8", now, || -> Result<()> {
                panic!("fenced enrollment")
            })
            .is_err()
    );
    site["auditKey"] = json!(key);
    std::fs::write(&file, site.to_string())?;
    assert!(Settings::load(&file).is_err());
    site.as_object_mut().unwrap().remove("auditKey");
    site.as_object_mut().unwrap().remove("retirementKey");
    std::fs::write(&file, site.to_string())?;
    assert!(Coordinator::open(Settings::load(&file)?).is_err());
    Ok(())
}

#[test]
fn independent_quorum_survives_restart_and_rechecks_every_reviewer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("site.json");
    let configure = |n| {
        std::fs::write(&file,json!({"tenant":"shop-8","profile":"management","database":"db","tlsConfig":"unused","reviewQuorum":n}).to_string())
    };
    for n in [0, 3] {
        configure(n)?;
        assert!(Settings::load(&file).is_err());
    }
    configure(2)?;
    let c = Coordinator::open(Settings::load(&file)?)?;
    accept(&c)?;
    let p = proposal(&verify_cases(CASES)?["fixture"])?;
    let op = call(&c, "requester", "operations", json!(p), 202)?;
    let id = op["operationId"].as_str().unwrap();
    let path = format!("requests/{id}");
    approve(&c, &op)?;
    drop(c);
    configure(1)?;
    assert!(Coordinator::open(Settings::load(&file)?).is_err());
    configure(2)?;
    let c = Coordinator::open(Settings::load(&file)?)?;
    let pending = call(&c, "reviewer", &path, Value::Null, 200)?;
    assert_eq!(pending["reviewQuorum"], 2);
    assert_eq!(pending["independentVotes"], 1);
    assert_eq!(pending["status"], "pending");
    let now = i64::try_from(identity::now()?)?;
    c.db.lock().unwrap().write("shop-8", now, |s| {
        let mut o = s.get(id)?;
        let pin = o.digest.clone();
        let revision = o.revision;
        assert!(!o.valid_review(&s.a, now));
        s.a.aliases
            .insert("user/second-login".into(), "user/lee".into());
        for who in ["user/lee", "user/second-login", "user/ana"] {
            assert!(!s.decide(&mut o, who, revision, &pin, "approve", true)?);
        }
        assert!(!s.decide(&mut o, "user/pat", revision, &pin, "approve", false)?);
        assert!(s.decide(&mut o, "user/pat", revision, &pin, "approve", true)?);
        assert_eq!(o.preview()["independentVotes"], 2);
        assert!(o.valid_review(&s.a, now));
        s.a.reviewers.remove("user/lee");
        assert!(!o.valid_review(&s.a, now));
        assert!(!s.claim(&mut o, &p, "management", crate::store::Gate::Immediate)?);
        assert_eq!(s.balance(id)?["claims"], 0);
        Ok(())
    })
}

mod connected;
