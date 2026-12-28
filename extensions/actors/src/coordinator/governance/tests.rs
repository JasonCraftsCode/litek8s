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

fn parents() -> Value {
    json!([{"id":ANA,"role":"restrictive","duties":[]},{"id":STOCK,"role":"restrictive","duties":[]}])
}
#[test]
fn reviewed_parents_fence_old_grants_and_oversight_does_not_confer_other_rights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal");
    let c = site(&path)?;
    let mut edges = parents();
    edges.as_array_mut().unwrap().extend([
        json!({"id":ANA,"role":"delegating","duties":[]}),
        json!({"id":BEN,"role":"supervising","duties":["pause"]}),
    ]);
    grant(&c, json!({"type":"parents","parents":edges}))?;
    drop(c);
    let c = site(&path)?;
    c.db.lock().unwrap().write(TENANT, now()?, |s| {
        assert!(!s.a.can_invoke(BEN) && !s.a.reviewers.contains(BEN));
        assert!(!s.a.rights[SUPPORT].contains("agentMayPerform"));
        assert!(s.a.graph.oversight(SUPPORT, BEN, "pause"));
        assert!(!s.a.graph.oversight(SUPPORT, BEN, "revoke"));
        Ok(())
    })?;
    grant(
        &c,
        json!({"type":"grant","principal":SUPPORT,"right":"agentMayPerform","enabled":true,"expiresAt":now()?+300}),
    )?;
    post(
        &c,
        peer(BEN, "requester"),
        json!({"change":"inspectGovernance"}),
        403,
    )?;
    post(
        &c,
        peer(BEN, "requester"),
        json!({"change":"oversight","revision":3,"duty":"revoke"}),
        403,
    )?;
    let answer = post(
        &c,
        peer(BEN, "requester"),
        json!({"change":"oversight","revision":3,"duty":"pause"}),
        200,
    )?;
    assert!(answer.get("cleanup").is_none());
    assert!(
        c.db.lock()
            .unwrap()
            .write(TENANT, now()?, |s| Ok(s.a.suspended))?
    );
    Ok(())
}

#[test]
fn parent_validation_refuses_cycles_duplicate_roles_unproved_delegation_and_root_removal()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = site(&tmp.path().join("journal"))?;
    for extra in [
        json!({"id":SUPPORT,"role":"restrictive","duties":[]}),
        json!({"id":STOCK,"role":"restrictive","duties":[]}),
        json!({"id":BEN,"role":"delegating","duties":[]}),
        json!({"id":BEN,"role":"supervising","duties":["view"]}),
        json!({"id":ANA,"role":"delegating","duties":["pause"]}),
    ] {
        let mut edges = parents();
        edges.as_array_mut().unwrap().push(extra);
        post(
            &c,
            peer(MIRA, "owner"),
            json!({"change":"proposeGovernance","revision":1,"reason":"extra role",
            "amendment":{"type":"parents","parents":edges}}),
            403,
        )?;
    }
    post(
        &c,
        peer(MIRA, "owner"),
        json!({"change":"proposeGovernance","revision":1,"reason":"root",
        "amendment":{"type":"parents","parents":[]}}),
        403,
    )?;
    assert_eq!(inspect(&c)?["revision"], 1);
    Ok(())
}

fn mandate() -> Result<Value> {
    Ok(
        json!({"type":"mandate","group":"group/support","manager":MIRA,"trigger":BEN,"warehouse":"West",
        "units":2,"ceiling":100,"expiresAt":now()?+480}),
    )
}
#[test]
fn group_path_binds_represented_party_and_cannot_rescue_personal_work() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("journal");
    let c = site(&path)?;
    grant(&c, shared("group/support")?)?;
    let mut proposal = crate::rehearsal::proposal(&verify_cases(CASES)?["fixture"])?;
    proposal.arguments.quantity = 2;
    let invoke = json!({"change":"invokeMandate","group":"group/support","proposal":proposal});
    post(&c, peer(BEN, "requester"), invoke.clone(), 403)?;
    grant(&c, mandate()?)?;
    let mut personal = proposal.clone();
    personal.request_key = "individual".into();
    let (status, _) = c.handle(
        peer(BEN, "requester"),
        "POST",
        "/v1alpha1/operations",
        json!(personal),
    )?;
    assert_eq!(status, 403);
    post(&c, peer(ANA, "requester"), invoke.clone(), 403)?;
    let mut enlarged = invoke.clone();
    enlarged["proposal"]["arguments"]["quantity"] = json!(3);
    post(&c, peer(BEN, "requester"), enlarged, 403)?;
    let mut changed = invoke.clone();
    changed["proposal"]["action"] = json!("support.reserveOwnOrder@1");
    post(&c, peer(BEN, "requester"), changed, 403)?;
    drop(c);
    let c = site(&path)?;
    let op = post(&c, peer(BEN, "requester"), invoke.clone(), 202)?;
    assert_eq!(op["intent"]["represented"], "group/support");
    assert_eq!(op["intent"]["initiator"], BEN);
    assert_eq!(op["status"], "pending");
    let id = op["operationId"].as_str().unwrap();
    let path = format!("/v1alpha1/requests/{id}/decisions");
    let decision = json!({"decision":"approve","revision":op["revision"],"digest":op["digest"]});
    assert_eq!(
        c.handle(peer(LEE, "reviewer"), "POST", &path, decision)?.0,
        200
    );
    c.db.lock().unwrap().write(TENANT, now()?, |s| {
        let op = s.get(id)?;
        assert!(op.valid_review(&s.a, s.now));
        assert_eq!(s.a.limits(&op.attempt), (2, 100));
        let inputs =
            s.a.policy_inputs(&op.proposal, BEN, &BTreeSet::new(), &op.attempt);
        assert!(
            inputs
                .iter()
                .all(|v| v["context"]["actingFor"] == json!({"type":"group","id":"group/support"}))
        );
        assert!(!s.a.rights.contains_key(BEN));
        Ok(())
    })?;
    revoke(
        &c,
        json!({"type":"membership","group":"group/support","human":BEN,"enabled":false}),
    )?;
    grant(
        &c,
        json!({"type":"membership","group":"group/support","human":BEN,"enabled":true}),
    )?;
    post(&c, peer(BEN, "requester"), invoke, 403)?;
    c.db.lock().unwrap().write(TENANT, now()?, |s| {
        let op = s.get(id)?;
        assert!(op.cancelled && op.vote.is_none());
        assert_eq!(s.a.limits(&op.attempt), (0, 0));
        assert!(
            !s.a.evaluate(&proposal, BEN, &BTreeSet::new(), &op.attempt, s.now)
                .active
        );
        Ok(())
    })?;
    Ok(())
}

#[test]
fn a_mandate_requires_the_manager_and_every_restrictive_parent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = site(&tmp.path().join("journal"))?;
    grant(&c, shared("group/support")?)?;
    let mut change = json!({"change":"proposeGovernance","revision":2,"reason":"group work","amendment":mandate()?});
    post(&c, peer("ops", "operator"), change.clone(), 403)?;
    change["amendment"]["warehouse"] = json!("East");
    post(&c, peer(MIRA, "owner"), change.clone(), 403)?;
    change["amendment"]["warehouse"] = json!("West");
    change["amendment"]["trigger"] = json!("user/lee");
    post(&c, peer(MIRA, "owner"), change, 403)?;
    grant(&c, mandate()?)?;
    revoke(&c, json!({"type":"endMandate","group":"group/support"}))?;
    assert_eq!(inspect(&c)?["revision"], 4);
    Ok(())
}

fn personal(path: &Path, confirm: bool) -> Result<Coordinator> {
    let settings: Settings = parse(
        json!({"database":path,"profile":"management","tenant":TENANT,"tlsConfig":"unused",
        "governance":{"profile":"personal","owner":ANA,"allowOwnerConfirmation":confirm,
        "transitionReviewer":LEE,"organizationalReviewers":["user/pat"]}}),
    )?;
    let c = Coordinator::open(settings)?;
    for actor in [SUPPORT, STOCK, INVENTORY] {
        let (status, staged) = c.handle(
            peer("ops", "operator"),
            "POST",
            "/v1alpha1/actors",
            json!({"actor":actor,"owner":ANA,"requestKey":actor}),
        )?;
        if status == 200 {
            continue;
        }
        ensure!(status == 202, "unaccepted actor");
        let path = format!(
            "/v1alpha1/ownership/{}/accept",
            staged["id"].as_str().unwrap()
        );
        assert_eq!(
            c.handle(peer(ANA, "owner"), "POST", &path, json!({"revision":1}))?
                .0,
            200
        );
    }
    Ok(c)
}
#[test]
fn personal_owner_confirmation_requires_a_distinct_fresh_session_and_counts_no_vote() -> Result<()>
{
    for enabled in [true, false] {
        let tmp = tempfile::tempdir()?;
        let c = personal(&tmp.path().join("personal"), enabled)?;
        let (_, op) = c.handle(
            peer(ANA, "requester"),
            "POST",
            "/v1alpha1/operations",
            json!(crate::rehearsal::proposal(
                &verify_cases(CASES)?["fixture"]
            )?),
        )?;
        assert_eq!(op["status"], "pending");
        let path = format!(
            "/v1alpha1/requests/{}/decisions",
            op["requestId"].as_str().unwrap()
        );
        let body = json!({"decision":"confirm","digest":op["digest"],"revision":op["revision"]});
        assert_eq!(
            c.handle(peer(ANA, "requester"), "POST", &path, body.clone())?
                .0,
            403
        );
        let mut stale = peer(ANA, "owner");
        stale.fresh = false;
        assert_eq!(c.handle(stale, "POST", &path, body.clone())?.0, 403);
        let (status, approved) = c.handle(peer(ANA, "owner"), "POST", &path, body)?;
        assert_eq!(status, if enabled { 200 } else { 403 });
        if enabled {
            assert_eq!(approved["ownerConfirmation"], true);
            let events = c
                .handle(peer(ANA, "owner"), "GET", "/v1alpha1/events", Value::Null)?
                .1;
            assert!(
                events["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["event"]["kind"] == "owner_confirmation"
                        && v["event"]["evidence"]["independentVotes"] == 0)
            );
        }
    }
    Ok(())
}

#[test]
fn personal_to_organizational_is_reviewed_only_by_the_enrolled_transition_human() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("personal");
    let c = personal(&path, true)?;
    let proposal = |amendment: Value| json!({"change":"proposeGovernance","revision":1,"reason":"team enrollment","amendment":amendment});
    post(
        &c,
        peer(ANA, "owner"),
        proposal(shared("group/support")?),
        403,
    )?;
    post(
        &c,
        peer(LEE, "reviewer"),
        json!({"change":"inspectGovernance"}),
        403,
    )?;
    let pending = post(
        &c,
        peer(ANA, "owner"),
        proposal(json!({"type":"organizational"})),
        202,
    )?;
    post(&c, peer("user/pat", "reviewer"), approval(&pending), 403)?;
    post(&c, peer(ANA, "owner"), approval(&pending), 403)?;
    let transition = post(
        &c,
        peer(LEE, "reviewer"),
        json!({"change":"inspectGovernance"}),
        200,
    )?;
    assert_eq!(transition["pending"], pending);
    assert!(transition.get("standing").is_none());
    drop(c);
    assert!(Coordinator::management(&path, TENANT).is_err());
    assert!(personal(&path, false).is_err());
    let c = personal(&path, true)?;
    post(&c, peer(LEE, "reviewer"), approval(&pending), 200)?;
    drop(c);
    let c = personal(&path, true)?;
    let state = inspect(&c)?;
    assert_eq!(state["personal"], false);
    assert_eq!(state["reviewers"], json!(["user/pat"]));
    post(
        &c,
        peer(LEE, "reviewer"),
        json!({"change":"inspectGovernance"}),
        403,
    )?;
    let mut request = proposal(shared("group/support")?);
    request["revision"] = json!(2);
    let p = post(&c, peer(ANA, "owner"), request, 202)?;
    post(&c, peer("user/pat", "reviewer"), approval(&p), 200)?;
    Ok(())
}

fn catalog_site(root: &Path) -> Result<Coordinator> {
    let site = root.join("site.json");
    if !site.exists() {
        std::fs::write(
            root.join("policy.json"),
            include_bytes!("../../../policies/starter.json"),
        )?;
        std::fs::write(&site,json!({"database":"journal","profile":"management","tenant":TENANT,"tlsConfig":"unused",
            "policyConfig":{"catalog":"policy.json","providers":[]}}).to_string())?;
    }
    let c = Coordinator::open(Settings::load(&site)?)?;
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
fn edit(revision: u64, engine: Engine) -> Value {
    let catalog = crate::policy::CatalogSpec::starter(
        TENANT,
        revision + 27,
        engine,
        BTreeSet::from([LEE.into()]),
    );
    json!({"change":"proposeGovernance","revision":revision,"reason":"reviewed inventory catalog",
        "amendment":{"type":"catalog","catalog":catalog}})
}
#[test]
fn only_the_active_reviewer_can_install_a_recompiled_local_catalog_across_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = catalog_site(tmp.path())?;
    let other = catalog_site(tmp.path())?;
    let candidate = edit(1, Engine::Cedar);
    post(&c, peer(MIRA, "owner"), candidate.clone(), 403)?;
    let pending = post(&c, peer("ops", "operator"), candidate, 202)?;
    assert_eq!(pending["impact"]["policy"]["shadow"]["probes"], 228);
    let review = approval(&pending);
    post(&c, peer("user/pat", "reviewer"), review.clone(), 403)?;
    assert_eq!(inspect(&c)?["revision"], 1);
    drop(c);
    let c = catalog_site(tmp.path())?;
    post(&c, peer(LEE, "reviewer"), review.clone(), 200)?;
    post(&other, peer(LEE, "reviewer"), review, 409)?;
    for service in [&other, &catalog_site(tmp.path())?] {
        let info = service
            .handle(
                peer("ops", "operator"),
                "GET",
                "/v1alpha1/integrations",
                Value::Null,
            )?
            .1;
        assert_eq!(info["policy"]["revision"], 28);
        let (_, answer) = service.handle(
            peer(ANA, "requester"),
            "POST",
            "/v1alpha1/access/preview",
            json!(crate::rehearsal::proposal(
                &verify_cases(CASES)?["fixture"]
            )?),
        )?;
        assert_eq!(answer["checks"][0]["authority"], "cedar");
        assert_eq!(
            answer["checks"][0]["mappingDigest"],
            info["policy"]["catalogDigest"]
        );
    }
    std::fs::write(
        tmp.path().join("policy.json"),
        edit(1, Engine::Cedar)["amendment"]["catalog"].to_string(),
    )?;
    assert!(catalog_site(tmp.path()).is_err());
    Ok(())
}
#[test]
fn unsafe_rollback_candidate_self_review_and_substituted_bundle_are_blocked() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let c = catalog_site(tmp.path())?;
    let mut candidate = edit(1, Engine::Cel);
    candidate["amendment"]["catalog"]["reviewers"] = json!(["ops"]);
    post(&c, peer("ops", "operator"), candidate, 403)?;
    let mut candidate = edit(1, Engine::Cel);
    candidate["amendment"]["catalog"]["assignments"][1]["binding"] =
        json!({"authority":"cel","format":"cel-expression","source":"false"});
    let pending = post(&c, peer("ops", "operator"), candidate, 202)?;
    let change = approval(&pending);
    let mut forged = change.clone();
    forged["amendment"] = edit(1, Engine::Cel)["amendment"].clone();
    post(&c, peer(LEE, "reviewer"), forged, 400)?;
    post(&c, peer(LEE, "reviewer"), change, 200)?;
    post(&c, peer("ops", "operator"), edit(2, Engine::Cel), 403)?;
    assert_eq!(inspect(&c)?["revision"], 2);
    let (_, answer) = c.handle(
        peer(ANA, "requester"),
        "POST",
        "/v1alpha1/access/preview",
        json!(crate::rehearsal::proposal(
            &verify_cases(CASES)?["fixture"]
        )?),
    )?;
    assert_eq!(answer["ordinaryDecision"]["decision"], "deny");
    Ok(())
}
