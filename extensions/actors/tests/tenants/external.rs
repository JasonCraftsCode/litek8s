//! A second OS process makes the laptop check over real mTLS. The local
//! fixture launches and measures that process before signing its observation.
//! Only the test verifier holds the signing key. No remote trust is implied.
use super::*;
use ed25519_dalek::{Signer, SigningKey};
use std::process::Stdio;
use tokio::{io::AsyncWriteExt, process::Command};

const CLIENTS: &[(&str, &str)] = &[
    ("externalAgent", "external/laptop"),
    ("externalCaller", "external/observer"),
];
const PREVIEW: &str = "external/preview";
const ACTION: &str = "support.availability@1";

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn config(path: impl AsRef<Path>) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn verifier() -> Result<SigningKey> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("fixture entropy"))?;
    Ok(SigningKey::from_bytes(&bytes))
}
fn configure(site: &Tenant, key: &SigningKey) -> Result<()> {
    let mut cfg = config(site.path())?;
    cfg["external"] = json!({"verifierKey":hex::encode(key.verifying_key().to_bytes())});
    write(&site.path(), &cfg)
}

async fn enroll(site: &Tenant, client: &str, binary: Option<&str>, expires: u64) -> Result<Value> {
    let mut request = json!({"clientId":client,"expiresAt":expires});
    if let Some(binary) = binary {
        request["binarySha256"] = json!(binary);
    }
    let pending = site
        .call("operator", "external/enroll", request, 202)
        .await?;
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["owner"], "user/owner");
    let consent = json!({"clientId":client,"grantId":pending["grantId"]});
    site.call("operator", "external/accept", consent.clone(), 403)
        .await?;
    site.call(
        "owner",
        "external/accept",
        json!({"clientId":client,"grantId":"substituted"}),
        403,
    )
    .await?;
    let active = site
        .call("owner", "external/accept", consent.clone(), 200)
        .await?;
    assert_eq!(active["status"], "active");
    assert_eq!(active["boundary"]["managedWorkload"], false);
    Ok(consent)
}
fn signed(key: &SigningKey, observation: &Value) -> Result<Value> {
    let message = serde_jcs::to_vec(&("litek8s-actors/external-laptop/v1", observation))?;
    Ok(
        json!({"action":ACTION,"observation":observation,"signature":hex::encode(key.sign(&message).to_bytes())}),
    )
}
async fn laptop_request() -> Result<()> {
    let data: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let url = data["url"].as_str().context("preview URL")?;
    ensure!(url.starts_with("https://127.0.0.1:") && url.ends_with("/v1alpha1/external/preview"));
    let client = Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .tls_certs_only([reqwest::Certificate::from_pem(
            data["ca"].as_str().unwrap().as_bytes(),
        )?])
        .identity(reqwest::Identity::from_pem(
            data["pem"].as_str().unwrap().as_bytes(),
        )?)
        .timeout(Duration::from_secs(5))
        .build()?;
    let response = client.post(url).json(&data["request"]).send().await?;
    assert_eq!(response.status(), 200);
    let result = response.json::<Value>().await?;
    assert_eq!(result["available"], true);
    assert_eq!(result["role"], "externalAgent");
    assert_eq!(result["boundary"]["remoteTermination"], "unconfirmed");
    assert_eq!(result["boundary"]["managedWorkload"], false);
    assert!(result.get("owner").is_none() && result.get("order").is_none());
    println!("laptop availability checked over mTLS");
    Ok(())
}

#[tokio::test]
async fn laptop_client_proof_expiry_and_revocation() -> Result<()> {
    // The child is the actual HTTPS client. Use the same compiled executable
    // so the verifier can measure it without another runtime or test binary.
    if std::env::var_os("LK17_LAPTOP_CHILD").is_some() {
        return laptop_request().await;
    }
    let temp = tempfile::tempdir()?;
    let mut site = Tenant::provision_with(temp.path(), "north", false, CLIENTS).await?;
    let key = verifier()?;
    configure(&site, &key)?;
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let binary = std::env::current_exe()?;
    let digest = hex::encode(Sha256::digest(fs::read(&binary)?));
    let approval = enroll(&site, "external/laptop", Some(&digest), now()? + 300).await?;
    let tls = config(site.root.join("tls.json"))?;
    let leaf = tls["identities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pin| pin["role"] == "externalAgent")
        .unwrap();
    let mut child = Command::new(binary)
        .env_clear()
        .env("LK17_LAPTOP_CHILD", "1")
        .current_dir(temp.path())
        .args([
            "--exact",
            "external::laptop_client_proof_expiry_and_revocation",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let issued = now()?;
    let mut observation = json!({"audience":"POST /v1alpha1/external/preview","action":ACTION,
        "tenant":"north","grantId":approval["grantId"],"clientId":"external/laptop",
        "leafSha256":leaf["sha256"],"owner":"user/owner","environment":"laptop","binarySha256":digest,
        "processId":child.id().context("live process")?,"sequence":1,"issuedAt":issued,"expiresAt":issued+30});
    let valid = signed(&key, &observation)?;
    let input = json!({"url":format!("{}/{PREVIEW}",site.base),"ca":site.ca.pem(),
        "pem":fs::read_to_string(site.root.join("externalAgent.pem"))?,"request":valid});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input)?)
        .await?;
    let output = timeout(Duration::from_secs(10), child.wait_with_output()).await??;
    let stdout = String::from_utf8(output.stdout)?;
    ensure!(
        output.status.success() && stdout.contains("laptop availability checked over mTLS"),
        "child did not verify preview"
    );
    site.stop().await?;
    site.start().await?;
    site.call("externalAgent", PREVIEW, valid.clone(), 403)
        .await?;
    site.call("externalCaller", PREVIEW, valid, 403).await?;
    site.call("externalAgent", PREVIEW, json!({"action":ACTION}), 403)
        .await?;
    observation["sequence"] = json!(2);
    // These subsequent negative probes use the fixture's running process.
    observation["processId"] = json!(std::process::id());
    let issued = now()?;
    observation["issuedAt"] = json!(issued);
    observation["expiresAt"] = json!(issued + 30);
    site.call(
        "externalAgent",
        PREVIEW,
        signed(&verifier()?, &observation)?,
        403,
    )
    .await?;
    for (field, replacement) in [
        ("owner", json!("user/reviewer")),
        ("clientId", json!("external/observer")),
        ("action", json!("inventory.reserve@1")),
        ("audience", json!("POST /v1alpha1/operations")),
        ("tenant", json!("south")),
        ("binarySha256", json!("a".repeat(64))),
        ("leafSha256", json!("b".repeat(64))),
        ("environment", json!("trustedJob")),
        ("expiresAt", json!(issued + 31)),
        ("issuedAt", json!(issued + 20)),
        ("sequence", json!(4)),
    ] {
        let mut other = observation.clone();
        other[field] = replacement;
        site.call("externalAgent", PREVIEW, signed(&key, &other)?, 403)
            .await?;
    }
    let mut altered = signed(&key, &observation)?;
    altered["observation"]["processId"] = json!(std::process::id() + 1);
    site.call("externalAgent", PREVIEW, altered, 403).await?;
    let expires = now()? + 1;
    observation["expiresAt"] = json!(expires);
    let expiring = signed(&key, &observation)?;
    while now()? < expires {
        sleep(Duration::from_millis(25)).await;
    }
    site.call("externalAgent", PREVIEW, expiring, 403).await?;
    let issued = now()?;
    observation["issuedAt"] = json!(issued);
    observation["expiresAt"] = json!(issued + 30);
    let duplicate = signed(&key, &observation)?;
    let send = || {
        site.clients["externalAgent"]
            .post(format!("{}/{PREVIEW}", site.base))
            .json(&duplicate)
            .send()
    };
    let (a, b) = tokio::try_join!(send(), send())?;
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 403]);
    let status = site.call("operator", "external", Value::Null, 200).await?;
    assert_eq!(status["items"][0]["lastSequence"], 2);
    assert_eq!(status["boundary"]["remoteState"], "unknown");
    observation["sequence"] = json!(3);
    let revoked = site.call("owner", "external/revoke", approval, 200).await?;
    assert_eq!(revoked["boundary"]["remoteTermination"], "unconfirmed");
    site.stop().await?;
    site.start().await?;
    site.call("externalAgent", PREVIEW, signed(&key, &observation)?, 403)
        .await?;
    let events = site
        .call("operator", "events", Value::Null, 200)
        .await?
        .to_string();
    assert!(events.contains("observationDigest") && events.contains("remoteTermination"));
    assert!(!events.contains("signature") && !events.contains("processId"));
    site.stop().await
}

#[tokio::test]
async fn caller_has_one_grant_no_inherited_access_and_no_reenrollment() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut site = Tenant::provision_with(temp.path(), "north", false, CLIENTS).await?;
    assert!(coordinator::preflight(&site.path()).is_err());
    let key = verifier()?;
    configure(&site, &key)?;
    let tls_path = site.root.join("tls.json");
    let tls = config(&tls_path)?;
    for (field, value) in [
        ("subject", json!("user/customer")),
        ("tenant", json!("south")),
        ("verifiedAt", json!(now()?)),
    ] {
        let mut bad = tls.clone();
        bad["identities"][4][field] = value;
        write(&tls_path, &bad)?;
        assert!(coordinator::preflight(&site.path()).is_err());
    }
    write(&tls_path, &tls)?;
    site.start().await?;
    let action = json!({"action":ACTION});
    let grant = json!({"clientId":"external/observer","expiresAt":now()?+120});
    site.call("operator", "external/enroll", grant.clone(), 403)
        .await?;
    site.enroll(site.invite().await?).await?;
    let op = site.propose().await?;
    for role in ["externalCaller", "externalAgent"] {
        site.call(role, PREVIEW, action.clone(), 403).await?;
        site.call(role, "external/enroll", grant.clone(), 403)
            .await?;
        site.call(role, "external", Value::Null, 403).await?;
    }
    site.call(
        "operator",
        "external/enroll",
        json!({"clientId":"external/laptop","expiresAt":now()?+120}),
        403,
    )
    .await?;
    site.call(
        "operator",
        "external/enroll",
        json!({"clientId":"external/observer","expiresAt":now()?+3900}),
        403,
    )
    .await?;
    let pending = site
        .call("operator", "external/enroll", grant.clone(), 202)
        .await?;
    site.call("externalCaller", PREVIEW, action.clone(), 403)
        .await?;
    let target = json!({"clientId":"external/observer","grantId":pending["grantId"]});
    site.call("owner", "external/accept", target.clone(), 200)
        .await?;
    site.call("operator", "external/enroll", grant, 409).await?;
    let result = site
        .call("externalCaller", PREVIEW, action.clone(), 200)
        .await?;
    assert_eq!(result["role"], "externalCaller");
    assert_eq!(result["boundary"]["execution"], false);
    for role in ["externalCaller", "externalAgent"] {
        for (route, body) in [
            ("events", Value::Null),
            ("requests", Value::Null),
            ("assignments", Value::Null),
            ("operations", site.proposal("forbidden")),
            ("runs", json!({})),
            ("external/revoke", target.clone()),
            ("actors/support/changes", json!({"change":"suspend"})),
            (PREVIEW, json!({"action":ACTION,"owner":"user/owner"})),
            (PREVIEW, json!({"action":ACTION,"subject":"user/customer"})),
            (PREVIEW, json!({"action":"inventory.reserve@1"})),
        ] {
            site.call(role, route, body, 403).await?;
        }
        site.call(
            role,
            &format!("requests/{}/decisions", op["operationId"].as_str().unwrap()),
            json!({"decision":"approve","revision":1,"digest":op["digest"]}),
            403,
        )
        .await?;
    }
    site.call("operator", "external/revoke", target.clone(), 200)
        .await?;
    site.call("externalCaller", PREVIEW, action.clone(), 403)
        .await?;
    let expires = now()? + 2;
    let renewed = enroll(&site, "external/observer", None, expires).await?;
    assert_ne!(renewed["grantId"], target["grantId"]);
    site.call("operator", "external/revoke", target, 403)
        .await?;
    site.call("externalCaller", PREVIEW, action.clone(), 200)
        .await?;
    while now()? < expires {
        sleep(Duration::from_millis(25)).await;
    }
    site.call("externalCaller", PREVIEW, action.clone(), 403)
        .await?;
    assert_eq!(
        site.call("operator", "external", Value::Null, 200).await?["items"][0]["status"],
        "expired"
    );
    enroll(&site, "external/observer", None, now()? + 60).await?;
    site.stop().await?;
    configure(&site, &verifier()?)?;
    site.start().await?;
    site.call("externalCaller", PREVIEW, action.clone(), 403)
        .await?;
    site.stop().await?;
    configure(&site, &key)?;
    site.start().await?;
    site.call("externalCaller", PREVIEW, action, 403).await?;
    assert_eq!(
        site.call("operator", "external", Value::Null, 200).await?["items"][0]["status"],
        "revoked"
    );
    site.stop().await
}
