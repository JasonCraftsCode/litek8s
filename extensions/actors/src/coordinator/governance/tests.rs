use super::*;

const PATH: &str = "/v1alpha1/actors/support/changes";
const TENANT: &str = "shop-8";
const MIRA: &str = "user/mira";
const ANA: &str = "user/ana";
const LEE: &str = "user/lee";
const BEN: &str = "user/ben";
fn peer(name: &str, role: &str) -> Caller {
    Caller {
        tenant: TENANT.into(),
        subject: name.into(),
        role: role.into(),
        fresh: true,
    }
}
fn now() -> Result<i64> {
    Ok(i64::try_from(identity::now()?)?)
}
fn post(c: &Coordinator, caller: Caller, body: Value, status: u16) -> Result<Value> {
    let (code, reply) = c.handle(caller, "POST", PATH, body)?;
    ensure!(
        code == status,
        "expected {status}, received {code}: {reply}"
    );
    Ok(reply)
}
fn inspect(c: &Coordinator) -> Result<Value> {
    post(
        c,
        peer("ops", "operator"),
        json!({"change":"inspectGovernance"}),
        200,
    )
}
fn site(path: &Path) -> Result<Coordinator> {
    let c = Coordinator::management(path, TENANT)?;
    for (actor, who) in [(SUPPORT, MIRA), (STOCK, "user/sam"), (INVENTORY, "user/jo")] {
        let (code, staged) = c.handle(
            peer("ops", "operator"),
            "POST",
            "/v1alpha1/actors",
            json!({"actor":actor,"owner":who,"requestKey":actor}),
        )?;
        if code == 200 {
            continue;
        }
        ensure!(code == 202, "staging failed");
        let path = format!(
            "/v1alpha1/ownership/{}/accept",
            staged["id"].as_str().unwrap()
        );
        assert_eq!(
            c.handle(peer(who, "owner"), "POST", &path, json!({"revision":1}))?
                .0,
            200
        );
    }
    Ok(c)
}
fn stage(c: &Coordinator, amendment: Value) -> Result<Value> {
    post(
        c,
        peer(MIRA, "owner"),
        json!({"change":"proposeGovernance","reason":"support duty",
        "revision":inspect(c)?["revision"],"amendment":amendment}),
        202,
    )
}
fn approval(p: &Value) -> Value {
    json!({"change":"reviewGovernance","revision":p["revision"],"digest":p["digest"],"decision":"approve"})
}
fn grant(c: &Coordinator, change: Value) -> Result<Value> {
    let p = stage(c, change)?;
    post(c, peer(LEE, "reviewer"), approval(&p), 200)
}
fn revoke(c: &Coordinator, amendment: Value) -> Result<Value> {
    post(
        c,
        peer("ops", "operator"),
        json!({"change":"revokeGovernance","revision":inspect(c)?["revision"],
        "reason":"access retired","amendment":amendment}),
        200,
    )
}
fn shared(group: &str) -> Result<Value> {
    Ok(json!({"type":"sharing","group":group,"enabled":true,"expiresAt":now()?+600}))
}
#[test]
fn preview_pins_current_policy_and_restart_preserves_review_without_granting_access() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal");
    let c = site(&path)?;
    let staged = stage(&c, shared("group/support")?)?;
    assert_eq!(staged["impact"]["callersAdded"], json!([BEN]));
    assert_eq!(staged["impact"]["executionRightsChanged"], false);
    assert_eq!(inspect(&c)?["shared"], json!([]));
    drop(c);
    let c = site(&path)?;
    let mut swapped = approval(&staged);
    swapped["digest"] = json!("substitution");
    post(&c, peer(LEE, "reviewer"), swapped, 409)?;
    let mut stale = peer(LEE, "reviewer");
    stale.fresh = false;
    post(&c, stale, approval(&staged), 403)?;
    post(&c, peer(MIRA, "owner"), approval(&staged), 403)?;
    post(&c, peer(BEN, "reviewer"), approval(&staged), 403)?;
    post(&c, peer(LEE, "reviewer"), approval(&staged), 200)?;
    post(&c, peer(LEE, "reviewer"), approval(&staged), 409)?;
    assert_eq!(inspect(&c)?["revision"], 2);
    grant(&c, shared("group/backup")?)?;
    let lost = revoke(
        &c,
        json!({"type":"sharing","group":"group/support","enabled":false}),
    )?;
    assert_eq!(lost["impact"]["callersRemoved"], json!([]));
    let lost = revoke(
        &c,
        json!({"type":"membership","group":"group/backup","human":BEN,"enabled":false}),
    )?;
    assert_eq!(lost["impact"]["callersRemoved"], json!([BEN]));
    c.db.lock().unwrap().write(TENANT, now()?, |s| {
        assert!(!s.a.can_invoke(BEN));
        assert!(!s.a.rights.contains_key(BEN));
        Ok(())
    })?;
    Ok(())
}
#[test]
fn emergency_demotion_beats_review_and_expiry_cancels_only_unissued_work() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = site(&tmp.path().join("journal"))?;
    let pending = stage(&c, shared("group/support")?)?;
    revoke(&c, json!({"type":"reviewer","human":LEE,"enabled":false}))?;
    post(&c, peer(LEE, "reviewer"), approval(&pending), 409)?;
    assert!(inspect(&c)?["pending"].is_null());
    let staged = stage(&c, shared("group/support")?)?;
    post(&c, peer("user/pat", "reviewer"), approval(&staged), 200)?;
    let p = crate::rehearsal::proposal(&verify_cases(CASES)?["fixture"])?;
    c.db.lock().unwrap().write(TENANT, now()?, |s| {
        let old = s.propose("op", ANA, p.clone(), "management")?;
        assert_eq!(old.status, "pending");
        assert!(s.a.can_invoke(BEN));
        s.now += 700;
        assert!(
            !s.a.evaluate(&p, ANA, &BTreeSet::new(), "management", s.now)
                .active
        );
        sweep(s)?;
        assert!(!s.a.can_invoke(BEN));
        assert!(s.get("op")?.cancelled);
        assert!(s.a.governance.standing.is_empty());
        Ok(())
    })?;
    Ok(())
}
#[test]
fn self_promotion_unsupported_grants_and_emergency_widening_are_denied() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = site(&tmp.path().join("journal"))?;
    let p = stage(
        &c,
        json!({"type":"reviewer","human":BEN,"enabled":true,"expiresAt":now()?+300}),
    )?;
    post(&c, peer(BEN, "reviewer"), approval(&p), 403)?;
    let mut refusal = approval(&p);
    refusal["decision"] = json!("refuse");
    post(&c, peer(LEE, "reviewer"), refusal, 200)?;
    assert!(
        !inspect(&c)?["reviewers"]
            .as_array()
            .unwrap()
            .contains(&json!(BEN))
    );
    for (amendment, code) in [
        (shared("group/support")?, 403),
        (
            json!({"type":"grant","principal":BEN,"right":"administrator","enabled":false}),
            400,
        ),
        (
            json!({"type":"sharing","group":"group/missing","enabled":false}),
            403,
        ),
        (
            json!({"type":"grant","principal":ANA,"right":"mayInvoke","enabled":false,"expiresAt":now()?+100}),
            403,
        ),
    ] {
        post(
            &c,
            peer(MIRA, "owner"),
            json!({"change":"revokeGovernance","revision":1,"amendment":amendment,"reason":"urgent"}),
            code,
        )?;
    }
    assert_eq!(inspect(&c)?["revision"], 1);
    Ok(())
}
