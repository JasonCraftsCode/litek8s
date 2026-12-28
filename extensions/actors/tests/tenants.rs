//! Two independently provisioned mTLS sites deliberately share one journal,
//! display names, local user IDs and idempotency keys.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use litek8s_actors::coordinator;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair,
};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    net::TcpListener,
    task::JoinHandle,
    time::{sleep, timeout},
};

fn leaf(
    issuer: &Issuer<'_, KeyPair>,
    purpose: ExtendedKeyUsagePurpose,
) -> Result<(Certificate, KeyPair)> {
    let mut params = CertificateParams::new(vec!["127.0.0.1".into()])?;
    params.extended_key_usages.push(purpose);
    let key = KeyPair::generate()?;
    Ok((params.signed_by(&key, issuer)?, key))
}
fn client(ca: &Certificate, pem: &str) -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .https_only(true)
        .tls_certs_only([reqwest::Certificate::from_der(ca.der())?])
        .identity(reqwest::Identity::from_pem(pem.as_bytes())?)
        .timeout(Duration::from_secs(3))
        .pool_max_idle_per_host(0)
        .build()?)
}
fn write(path: &Path, obj: &Value) -> Result<()> {
    Ok(fs::write(path, serde_json::to_vec(obj)?)?)
}
struct Tenant {
    name: String,
    root: PathBuf,
    base: String,
    ca: Certificate,
    reviewer: String,
    clients: BTreeMap<&'static str, Client>,
    server: Option<JoinHandle<Result<()>>>,
}
impl Drop for Tenant {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

impl Tenant {
    async fn new(dir: &Path, name: &str) -> Result<Self> {
        Self::provision(dir, name, false).await
    }
    async fn provision(dir: &Path, name: &str, alternate: bool) -> Result<Self> {
        Self::provision_with(dir, name, alternate, &[]).await
    }
    async fn provision_with(
        dir: &Path,
        name: &str,
        alternate: bool,
        external: &[(&'static str, &'static str)],
    ) -> Result<Self> {
        let root = dir.join(name);
        fs::create_dir(&root)?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate()?;
        let ca = params.self_signed(&key)?;
        let issuer = Issuer::new(params, key);
        let (server, key) = leaf(&issuer, ExtendedKeyUsagePurpose::ServerAuth)?;
        fs::write(root.join("ca.pem"), ca.pem())?;
        fs::write(root.join("server.pem"), server.pem())?;
        fs::write(root.join("key.pem"), key.serialize_pem())?;
        let mut clients = BTreeMap::new();
        let mut identities = vec![];
        let mut reviewer = String::new();
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        for (role, subject) in [
            ("operator", "operator/install"),
            ("requester", "user/customer"),
            ("reviewer", "user/reviewer"),
            ("owner", "user/owner"),
        ] {
            let (cert, key) = leaf(&issuer, ExtendedKeyUsagePurpose::ClientAuth)?;
            let pem = cert.pem() + &key.serialize_pem();
            clients.insert(role, client(&ca, &pem)?);
            identities.push(json!({"tenant":name,"subject":subject,"role":role,
                "verifiedAt":now,"sha256":hex::encode(Sha256::digest(cert.der()))}));
            if role == "reviewer" {
                reviewer = pem;
            }
        }
        if alternate {
            let (cert, key) = leaf(&issuer, ExtendedKeyUsagePurpose::ClientAuth)?;
            clients.insert(
                "alternate",
                client(&ca, &(cert.pem() + &key.serialize_pem()))?,
            );
            identities.push(
                json!({"tenant":name,"subject":"user/alternate","role":"owner",
                "verifiedAt":now,"sha256":hex::encode(Sha256::digest(cert.der()))}),
            );
        }
        for &(role, subject) in external {
            let (cert, key) = leaf(&issuer, ExtendedKeyUsagePurpose::ClientAuth)?;
            let pem = cert.pem() + &key.serialize_pem();
            clients.insert(
                if role == "supervisor" { subject } else { role },
                client(&ca, &pem)?,
            );
            if role == "externalAgent" {
                fs::write(root.join("externalAgent.pem"), pem)?;
            }
            let mut entry = json!({"tenant":name,"subject":subject,"role":role,
                "sha256":hex::encode(Sha256::digest(cert.der()))});
            if subject.starts_with("user/") {
                entry["verifiedAt"] = json!(now);
            }
            identities.push(entry);
        }
        let tls = json!({"purpose":"management","listen":addr,
            "serverCert":"server.pem","serverKey":"key.pem","clientCa":"ca.pem",
            "allowedHosts":[addr.to_string()],"allowedOrigins":[],
            "enrollmentDb":"enrollment.sqlite","identities":identities});
        write(&root.join("tls.json"), &tls)?;
        let mut directory: Value =
            serde_json::from_slice(include_bytes!("../policies/directory.example.json"))?;
        directory["tenant"] = json!(name);
        if alternate {
            directory["people"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"user/alternate","displayName":"Alex","roles":["owner"]}));
        }
        directory["inventory"]["order"] = json!(format!("R-{name}"));
        directory["inventory"]["purpose"] = json!(format!("fulfil-{name}"));
        write(&root.join("directory.json"), &directory)?;
        write(
            &root.join("config.json"),
            &json!({"tenant":name,"profile":"management",
            "database":"../journal.sqlite","tlsConfig":"tls.json","directoryFile":"directory.json",
            "engine":if name=="north" {"cel"} else {"cedar"}}),
        )?;
        Ok(Self {
            name: name.into(),
            root,
            base: format!("https://{addr}/v1alpha1"),
            ca,
            reviewer,
            clients,
            server: None,
        })
    }
    fn path(&self) -> PathBuf {
        self.root.join("config.json")
    }
    async fn start(&mut self) -> Result<()> {
        let path = self.path();
        let preflight = coordinator::preflight(&path)?;
        assert_eq!(preflight["tenant"], self.name);
        assert_eq!(preflight["limits"]["units"], 5);
        assert_eq!(preflight["dispatch"], false);
        let server = tokio::spawn(async move { coordinator::run(&path).await });
        self.server = Some(server);
        timeout(Duration::from_secs(10), async {
            loop {
                if self.server.as_ref().unwrap().is_finished() {
                    self.server.take().unwrap().await??;
                    anyhow::bail!("tenant exited before readiness");
                }
                if let Ok(response) = self.clients["operator"]
                    .get(format!("{}/integrations", self.base))
                    .send()
                    .await
                {
                    let view = response.error_for_status()?.json::<Value>().await?;
                    assert_eq!(view["directoryDigest"], preflight["directoryDigest"]);
                    return Ok(());
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await?
    }
    async fn stop(&mut self) -> Result<()> {
        let server = self.server.take().context("inactive tenant")?;
        server.abort();
        ensure!(
            server.await.is_err_and(|e| e.is_cancelled()),
            "unexpected tenant exit"
        );
        Ok(())
    }
    async fn call(&self, role: &str, path: &str, body: Value, expected: u16) -> Result<Value> {
        let url = format!("{}/{path}", self.base);
        let request = if body.is_null() {
            self.clients[role].get(url)
        } else {
            self.clients[role].post(url).json(&body)
        };
        let response = request.send().await?;
        let status = response.status().as_u16();
        let value = response.json::<Value>().await?;
        assert_eq!(status, expected, "{} {role} {path} {value}", self.name);
        Ok(value)
    }
    async fn invite(&self) -> Result<Value> {
        Ok(self
            .call(
                "operator",
                "invitations",
                json!({"subject":"user/owner"}),
                200,
            )
            .await?["token"]
            .take())
    }
    async fn enroll(&self, token: Value) -> Result<()> {
        self.call("owner", "invitations/accept", json!({"token":token}), 200)
            .await?;
        self.call("owner", "events", Value::Null, 403).await?;
        self.call(
            "operator",
            "actors",
            json!({"owner":"user/customer","actor":"agent/support","requestKey":"wrong-role"}),
            403,
        )
        .await?;
        for (i, actor) in ["agent/support", "service/stock", "service/inventory"]
            .into_iter()
            .enumerate()
        {
            let assignment = self
                .call(
                    "operator",
                    "actors",
                    json!({"owner":"user/owner","actor":actor,"requestKey":format!("create-{i}")}),
                    202,
                )
                .await?;
            self.call(
                "owner",
                &format!("ownership/{}/accept", assignment["id"].as_str().unwrap()),
                json!({"revision":1}),
                200,
            )
            .await?;
        }
        Ok(())
    }
    fn proposal(&self, key: &str) -> Value {
        json!({"requestKey":key,"action":"inventory.reserve@1","target":{"order":format!("R-{}",self.name),"revision":9,"warehouse":"West"},
          "purpose":{"id":format!("fulfil-{}",self.name),"revision":2},"arguments":{"sku":"SKU-101","quantity":1}})
    }
    async fn propose(&self) -> Result<Value> {
        let result = self
            .call(
                "requester",
                "operations",
                self.proposal("same-request"),
                202,
            )
            .await?;
        assert_eq!(result["intent"]["tenant"], self.name);
        assert_eq!(result["intent"]["payer"], format!("account/{}", self.name));
        assert_eq!(
            result["intent"]["authority"]["directoryDigest"],
            coordinator::preflight(&self.path())?["directoryDigest"]
        );
        Ok(result)
    }
}

#[tokio::test]
async fn cross_tenant_certificates_invites_operations_reviews_and_history_are_isolated()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut north = Tenant::new(dir.path(), "north").await?;
    north.start().await?;
    let mut south = Tenant::new(dir.path(), "south").await?;
    south.start().await?;
    // Trust the target server's CA but use an independently enrolled client.
    let wrong = client(&north.ca, &south.reviewer)?;
    assert!(
        wrong
            .get(format!("{}/requests", north.base))
            .send()
            .await
            .is_err()
    );
    let north_token = north.invite().await?;
    let south_token = south.invite().await?;
    south
        .call(
            "owner",
            "invitations/accept",
            json!({"token":north_token}),
            403,
        )
        .await?;
    north.enroll(north_token).await?;
    south.enroll(south_token).await?;
    let (a, b) = tokio::try_join!(north.propose(), south.propose())?;
    assert_ne!(a["operationId"], b["operationId"]);
    assert_ne!(a["digest"], b["digest"]);
    let a_id = a["operationId"].as_str().unwrap();
    let b_id = b["operationId"].as_str().unwrap();
    let decide = json!({"revision":1,"decision":"approve","digest":a["digest"]});
    let review = format!("requests/{a_id}/decisions");
    south
        .call(
            "requester",
            "operations",
            north.proposal("foreign-order"),
            403,
        )
        .await?;
    south.call("reviewer", &review, decide.clone(), 403).await?;
    north
        .call("requester", &review, decide.clone(), 403)
        .await?;
    north.call("reviewer", &review, decide, 200).await?;
    north.stop().await?;
    south.stop().await?;
    for (site, id, other, status) in [
        (&mut north, a_id, b_id, "approved"),
        (&mut south, b_id, a_id, "pending"),
    ] {
        site.start().await?;
        site.call(
            "requester",
            &format!("operations/{other}"),
            Value::Null,
            403,
        )
        .await?;
        let current = site
            .call("requester", &format!("operations/{id}"), Value::Null, 200)
            .await?;
        assert_eq!(current["status"], status);
        let page = site.call("owner", "events", Value::Null, 200).await?;
        let items = page["items"].as_array().unwrap();
        assert!(
            !items.is_empty()
                && items
                    .iter()
                    .all(|event| event["event"]["tenant"] == site.name)
        );
        let history = page.to_string();
        assert!(history.contains(id) && !history.contains(other));
        site.call("requester", "events", Value::Null, 403).await?;
    }
    Ok(())
}

#[tokio::test]
async fn preflight_validates_every_credential_and_restart_rejects_directory_replacement()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = Tenant::new(dir.path(), "north").await?;
    let tls = site.root.join("tls.json");
    let original: Value = serde_json::from_slice(&fs::read(&tls)?)?;
    for (field, value) in [
        ("tenant", "south"),
        ("role", "human"),
        ("subject", "user/stranger"),
    ] {
        let mut invalid = original.clone();
        invalid["identities"][1][field] = json!(value);
        write(&tls, &invalid)?;
        assert!(coordinator::preflight(&site.path()).is_err(), "{field}");
    }
    let mut missing = original.clone();
    missing["identities"].as_array_mut().unwrap().remove(2);
    write(&tls, &missing)?;
    assert!(coordinator::preflight(&site.path()).is_err());
    write(&tls, &original)?;
    site.start().await?;
    site.stop().await?;
    let file = site.root.join("directory.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&file)?)?;
    changed["inventory"]["budgetMicros"] = json!(91);
    write(&file, &changed)?;
    let error = timeout(Duration::from_secs(3), coordinator::run(&site.path()))
        .await?
        .unwrap_err();
    assert!(
        error.to_string().contains("directory cannot be replaced"),
        "{error}"
    );
    Ok(())
}

#[path = "tenants/external.rs"]
mod external;
#[path = "tenants/issuer.rs"]
mod issuer;
#[path = "tenants/oversight.rs"]
mod oversight;

#[cfg(all(unix, feature = "rauthy-trial"))]
#[path = "tenants/rauthy.rs"]
mod rauthy;

#[tokio::test]
async fn a_stale_listener_cannot_redeem_invitations_or_reopen_a_retired_tenant() -> Result<()> {
    use ed25519_dalek::{Signer, SigningKey};
    use litek8s_actors::store::retirement::Action;
    let dir = tempfile::tempdir()?;
    let mut north = Tenant::provision(dir.path(), "north", true).await?;
    let mut south = Tenant::new(dir.path(), "south").await?;
    let signing = SigningKey::from_bytes(&[31; 32]);
    let mut settings: Value = serde_json::from_slice(&fs::read(north.path())?)?;
    settings["retirementKey"] = json!(hex::encode(signing.verifying_key().to_bytes()));
    settings["auditKey"] = settings["retirementKey"].clone();
    write(&north.path(), &settings)?;
    assert!(coordinator::preflight(&north.path()).is_err());
    settings.as_object_mut().unwrap().remove("auditKey");
    write(&north.path(), &settings)?;
    assert_eq!(
        coordinator::preflight(&north.path())?["retirementEnabled"],
        true
    );
    let path = north.root.join("tls.json");
    let mut tls: Value = serde_json::from_slice(&fs::read(&path)?)?;
    tls["allowedOrigins"] = json!(["https://client.example"]);
    write(&path, &tls)?;
    let discovery = |site: &Tenant, method: &str| {
        let params = if method == "initialize" {
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}})
        } else {
            json!({})
        };
        site.clients["requester"]
            .post(format!("{}/mcp", site.base.trim_end_matches("/v1alpha1")))
            .header("origin", "https://client.example")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
    };
    north.start().await?;
    south.start().await?;
    north.enroll(north.invite().await?).await?;
    south.enroll(south.invite().await?).await?;
    for method in ["initialize", "tools/list"] {
        assert!(
            discovery(&north, method)
                .send()
                .await?
                .status()
                .is_success()
        );
    }
    let pending = north.propose().await?;
    south.propose().await?;
    let invite = json!({"subject":"user/alternate"});
    let token = north
        .call("operator", "invitations", invite.clone(), 200)
        .await?["token"]
        .take();
    let revision = north
        .call("operator", "integrations", Value::Null, 200)
        .await?["ownershipRevision"]
        .take();
    north
        .call(
            "operator",
            "actors/support/changes",
            json!({"change":"suspend","revision":revision}),
            200,
        )
        .await?;
    let journal = dir.path().join("journal.sqlite");
    let plan = Action::Plan {
        journal: journal.clone(),
        tenant: "north".into(),
    }
    .run()?;
    let authorization = dir.path().join("approval.json");
    let signed = signing.sign(plan["signingInput"].as_str().unwrap().as_bytes());
    write(
        &authorization,
        &json!({"request":plan["request"],"signature":hex::encode(signed.to_bytes())}),
    )?;
    Action::Apply {
        journal,
        tenant: "north".into(),
        authorization,
    }
    .run()?;
    for method in ["initialize", "tools/list"] {
        let refused = discovery(&north, method).send().await?;
        assert_eq!(refused.status(), 503);
        let body = refused.json::<Value>().await?;
        assert!(body.get("result").is_none());
    }
    north
        .call(
            "alternate",
            "invitations/accept",
            json!({"token":token}),
            503,
        )
        .await?;
    north.call("operator", "invitations", invite, 503).await?;
    north
        .call("requester", "operations", north.proposal("new"), 503)
        .await?;
    north
        .call(
            "reviewer",
            &format!("operations/{}", pending["operationId"].as_str().unwrap()),
            Value::Null,
            503,
        )
        .await?;
    south.propose().await?;
    north.stop().await?;
    south.stop().await?;
    let err = timeout(Duration::from_secs(3), coordinator::run(&north.path()))
        .await?
        .unwrap_err();
    assert!(err.to_string().contains("retired"), "{err}");
    Ok(())
}
