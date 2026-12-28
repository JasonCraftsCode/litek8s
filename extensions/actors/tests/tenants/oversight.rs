//! Exercise setup and scoped access over mTLS, including a supervisor role
//! on the same approved human directory as the operator and reviewer.
use super::*;
const SERVICE: &str = "service/watch";
const HUMAN: &str = "user/duty";
const AGENT: &str = "agent/watch";
const CHANGES: &str = "actors/support/changes";
const PREVIEW: &str = "access/preview";
fn read(path: impl AsRef<Path>) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
async fn new(dir: &Path, tenant: &str) -> Result<Tenant> {
    let site = Tenant::provision_with(
        dir,
        tenant,
        false,
        &[
            ("supervisor", SERVICE),
            ("supervisor", AGENT),
            ("supervisor", HUMAN),
        ],
    )
    .await?;
    let path = site.root.join("directory.json");
    let mut directory = read(&path)?;
    directory["people"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":HUMAN,"displayName":"Duty","roles":["supervisor"]}));
    write(&path, &directory)?;
    assert!(
        coordinator::preflight(&site.path()).is_err(),
        "supervisor disabled by default"
    );
    let mut settings = read(site.path())?;
    settings["oversight"] = json!({"route":"critical-on-call","supervisors":[
        {"id":SERVICE,"owner":"user/owner","revision":format!("sha256:{}","1".repeat(64)),"permissions":["report","notify","pause","cancel"]},
        {"id":AGENT,"owner":"user/owner","revision":format!("sha256:{}","2".repeat(64)),"permissions":["report","notify"]},
        {"id":HUMAN,"owner":"user/owner","revision":"human","permissions":["report"]}
    ]});
    write(&site.path(), &settings)?;
    Ok(site)
}
fn draft(who: &str) -> Result<Value> {
    Ok(
        json!({"change":"proposeOversight","revision":0,"supervisor":who,
        "reason":"Investigate blocked transfers","mode":"observe","sources":["logs","monitoring","denials"],
        "fields":["marker","reason"],"permissions":["report"],"expiresAt":now()?+300,"escalationSeconds":300}),
    )
}
fn command(action: &str, who: &str, revision: u64) -> Value {
    json!({"change":action,"supervisor":who,"revision":revision,"reason":"Responder rotation at shift change"})
}
fn decision(pending: &Value) -> Value {
    json!({"change":"reviewOversight","supervisor":pending["assignment"]["supervisor"],
        "revision":pending["revision"],"digest":pending["digest"],"decision":"approve","reason":"Verified destination and limits"})
}

async fn activate(site: &Tenant, draft: Value) -> Result<Value> {
    let p = site.call("owner", CHANGES, draft, 202).await?;
    assert_eq!(p["status"], "pending");
    let active = site.call("reviewer", CHANGES, decision(&p), 200).await?;
    assert_eq!(active["status"], "active");
    assert_eq!(active["assignment"], p["assignment"]);
    Ok(active["assignment"].clone())
}

#[tokio::test]
async fn independent_assignments_survive_restart_and_never_expand_on_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = new(dir.path(), "shop-8").await?;
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let proposal = draft(SERVICE)?;
    let preview = site.call("owner", PREVIEW, proposal.clone(), 200).await?;
    assert_eq!(preview["sample"]["effects"], json!([]));
    assert_eq!(preview["missingSources"].as_array().unwrap().len(), 3);
    assert_eq!(preview["pauseAvailable"], false);
    for role in [SERVICE, HUMAN, AGENT] {
        site.call(role, "events", Value::Null, 403).await?;
        site.call(role, CHANGES, proposal.clone(), 403).await?;
    }
    site.call("reviewer", CHANGES, proposal.clone(), 403)
        .await?;
    site.call("operator", CHANGES, proposal.clone(), 403)
        .await?;
    let p = site.call("owner", CHANGES, proposal.clone(), 202).await?;
    assert_eq!(
        site.call("owner", CHANGES, proposal, 202).await?["digest"],
        p["digest"]
    );
    let accepted = decision(&p);
    site.call("owner", CHANGES, accepted.clone(), 403).await?;
    let mut other = accepted.clone();
    other["digest"] = json!("0".repeat(64));
    site.call("reviewer", CHANGES, other, 403).await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    site.stop().await?;
    site.start().await?;
    let approved = site
        .call("reviewer", CHANGES, accepted.clone(), 200)
        .await?;
    let binding = approved["assignment"].clone();
    assert_eq!(binding["tenant"], site.name);
    assert_eq!(binding["actor"], "agent/support");
    assert_eq!(binding["kind"], "service");
    assert_eq!(binding["revision"], 1);
    site.call("reviewer", CHANGES, accepted, 409).await?;
    let human = activate(&site, draft(HUMAN)?).await?;
    let mut agent = draft(AGENT)?;
    agent["mode"] = json!("alert");
    agent["permissions"] = json!(["report", "notify"]);
    let preview = site.call("reviewer", PREVIEW, agent.clone(), 200).await?;
    assert_eq!(
        preview["notification"]["recipients"]["initial"]["email"],
        "security/duty-inbox"
    );
    assert_eq!(preview["notification"]["delivery"], "unverified");
    assert!(!preview.to_string().contains("infra/"));
    let ai = activate(&site, agent).await?;
    assert_eq!(human["kind"], "human");
    assert_eq!(ai["kind"], "agent");
    for (role, assignment) in [(HUMAN, &human), (AGENT, &ai), (SERVICE, &binding)] {
        let effective = site
            .call(role, PREVIEW, json!({"profile":"oversight"}), 200)
            .await?;
        assert_eq!(&effective["assignment"], assignment);
        assert_eq!(effective["machineApproval"], false);
        assert_eq!(effective["directPodAccess"], false);
        let feed = site.call(role, "events", Value::Null, 200).await?;
        assert_eq!(feed["items"], json!([]));
        site.call(role, "operations", site.proposal("wrong-kind"), 403)
            .await?;
        site.call(role, "runs/forged/cancel", json!({}), 403)
            .await?;
        site.call(
            role,
            "requests/op/decisions",
            json!({"decision":"approve"}),
            403,
        )
        .await?;
    }
    let mut narrower = draft(SERVICE)?;
    narrower["revision"] = json!(1);
    narrower["sources"] = json!(["logs"]);
    narrower["fields"] = json!(["marker"]);
    narrower["permissions"] = json!([]);
    let narrow = activate(&site, narrower).await?;
    assert_eq!(narrow["revision"], 2);
    assert_eq!(narrow["id"], binding["id"]);
    let revert = command("restoreOversight", SERVICE, 2);
    let pending = site.call("owner", CHANGES, revert, 202).await?;
    assert_eq!(
        site.call(SERVICE, PREVIEW, json!({"profile":"oversight"}), 200)
            .await?["assignment"],
        narrow
    );
    let restored = site
        .call("reviewer", CHANGES, decision(&pending), 200)
        .await?;
    assert_eq!(
        restored["assignment"]["permissions"],
        binding["permissions"]
    );
    assert_eq!(restored["assignment"]["expiresAt"], binding["expiresAt"]);
    let pause = command("pauseOversight", SERVICE, 3);
    let paused = site.call("operator", CHANGES, pause.clone(), 200).await?;
    assert_eq!(paused["holdsReleased"], false);
    site.call("operator", CHANGES, pause, 409).await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    let resumed = activate(&site, command("restoreOversight", SERVICE, 4)).await?;
    assert_eq!(resumed["revision"], 5);
    site.call(
        "owner",
        CHANGES,
        command("revokeOversight", SERVICE, 5),
        200,
    )
    .await?;
    site.call(
        "owner",
        CHANGES,
        command("restoreOversight", SERVICE, 6),
        409,
    )
    .await?;
    site.stop().await?;
    site.start().await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    for (role, assignment) in [(AGENT, ai), (HUMAN, human)] {
        let feed = site.call(role, "events", Value::Null, 200).await?;
        assert_eq!(feed["assignment"], assignment["id"]);
        assert_eq!(feed["revision"], 1);
    }
    let evidence = site
        .call("owner", "events", Value::Null, 200)
        .await?
        .to_string();
    assert!(evidence.contains("oversightChanged") && evidence.contains("reasonDigest"));
    assert!(!evidence.contains("Investigate blocked transfers"));
    site.propose().await?;
    site.stop().await
}

#[tokio::test]
async fn grant_envelopes_bound_coverage_operators_and_images() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = new(dir.path(), "north").await?;
    let config = read(site.path())?;
    for (index, field, value) in [
        (0, "owner", json!("user/customer")),
        (0, "revision", json!("latest")),
        (1, "permissions", json!(["cancel"])),
        (2, "revision", json!("self-assured")),
        (0, "id", json!("agent/support")),
        (0, "permissions", json!(["review"])),
    ] {
        let mut wrong = config.clone();
        wrong["oversight"]["supervisors"][index][field] = value;
        write(&site.path(), &wrong)?;
        assert!(coordinator::preflight(&site.path()).is_err(), "{field}");
    }
    write(&site.path(), &config)?;
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    for (field, value, expected) in [
        ("sources", json!(["rawLogs"]), 403),
        ("fields", json!(["token"]), 403),
        ("permissions", json!(["review"]), 403),
        ("mode", json!("contain"), 403),
        ("reason", json!(" "), 400),
        ("run", json!("unknown-run"), 403),
        ("actor", json!("service/stock"), 400),
        ("owner", json!("user/reviewer"), 400),
        ("route", json!("other"), 400),
        ("expiresAt", json!(now()?), 403),
        ("expiresAt", json!(now()? + 90000), 403),
    ] {
        let mut bad = draft(SERVICE)?;
        bad[field] = value;
        site.call("owner", CHANGES, bad, expected).await?;
    }
    let mut unavailable = draft(SERVICE)?;
    unavailable["mode"] = json!("contain");
    unavailable["permissions"] = json!(["cancel"]);
    let view = site
        .call("operator", PREVIEW, unavailable.clone(), 200)
        .await?;
    assert_eq!(view["runCancellationAvailable"], false);
    site.call("owner", CHANGES, unavailable, 403).await?;
    let mut unbound = draft(SERVICE)?;
    unbound["mode"] = json!("alert");
    unbound["permissions"] = json!(["notify"]);
    let scoped = site.call("reviewer", PREVIEW, unbound.clone(), 200).await?;
    assert_eq!(scoped["missingNotificationBinding"], true);
    assert!(scoped["notification"].is_null());
    site.call("owner", CHANGES, unbound, 403).await?;
    let mut forbidden = draft(AGENT)?;
    forbidden["mode"] = json!("contain");
    forbidden["permissions"] = json!(["cancel"]);
    site.call("owner", PREVIEW, forbidden, 403).await?;
    let p = site.call("owner", CHANGES, draft(SERVICE)?, 202).await?;
    let mut rejected = decision(&p);
    rejected["decision"] = json!("refuse");
    site.call("reviewer", CHANGES, rejected, 200).await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    let service = activate(&site, draft(SERVICE)?).await?;
    let human = activate(&site, draft(HUMAN)?).await?;
    let ai = activate(&site, draft(AGENT)?).await?;
    site.stop().await?;
    let mut rotated = config.clone();
    rotated["oversight"]["supervisors"][0]["revision"] =
        json!(format!("sha256:{}", "9".repeat(64)));
    write(&site.path(), &rotated)?;
    let transport = site.root.join("tls.json");
    let mut tls = read(&transport)?;
    for pin in tls["identities"].as_array_mut().unwrap() {
        if pin["subject"] == HUMAN {
            pin["verifiedAt"] = json!(now()? - 301);
        }
    }
    write(&transport, &tls)?;
    site.start().await?;
    site.call(HUMAN, "events", Value::Null, 403).await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    assert_eq!(
        site.call(AGENT, "events", Value::Null, 200).await?["assignment"],
        ai["id"]
    );
    assert_ne!(service["id"], human["id"]);
    site.stop().await?;
    write(&site.path(), &config)?;
    site.start().await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    let view = site
        .call("owner", CHANGES, json!({"change":"inspectOversight"}), 200)
        .await?;
    assert_eq!(view["items"][0]["enabled"], false);
    assert_eq!(view["items"][0]["revision"], 2);
    site.stop().await
}

#[tokio::test]
async fn changing_the_recipient_plan_invalidates_approval_and_keeps_unrelated_reads() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut site = new(dir.path(), "shop-8").await?;
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let mut alert = draft(SERVICE)?;
    alert["mode"] = json!("alert");
    alert["permissions"] = json!(["report", "notify"]);
    let active = activate(&site, alert.clone()).await?;
    let human = activate(&site, draft(HUMAN)?).await?;
    let pin = active["bindingDigest"]
        .as_str()
        .context("missing schedule digest")?;
    assert_eq!(pin.len(), 64);
    assert!(human.get("bindingDigest").is_none());
    site.stop().await?;
    let file = site.root.join("route.yaml");
    let definition = include_str!("../../contract/17-notification-route.yaml")
        .replacen("revision: 1", "revision: 2", 1)
        .replace("afterSeconds: 120", "afterSeconds: 90");
    fs::write(&file, &definition)?;
    let mut config = read(site.path())?;
    let plan = &mut config["oversight"]["routePlan"];
    *plan = json!({"path":file,"sha256":"0".repeat(64)});
    write(&site.path(), &config)?;
    assert!(coordinator::preflight(&site.path()).is_err());
    config["oversight"]["routePlan"]["sha256"] = json!(hex::encode(Sha256::digest(definition)));
    write(&site.path(), &config)?;
    site.start().await?;
    site.call(SERVICE, "events", Value::Null, 403).await?;
    assert_eq!(
        site.call(HUMAN, "events", Value::Null, 200).await?["assignment"],
        human["id"]
    );
    alert["revision"] = json!(2);
    let view = site.call("owner", PREVIEW, alert.clone(), 200).await?;
    assert_eq!(view["notification"]["stages"][1]["afterSeconds"], 90);
    assert_ne!(view["notification"]["bindingDigest"], pin);
    let replacement = activate(&site, alert).await?;
    assert_eq!(
        view["notification"]["bindingDigest"],
        replacement["bindingDigest"]
    );
    site.stop().await
}
