//! Synthetic local issuer and disposable actor CA. Exercise signed, scoped
//! credentials over both transports without a broker or a live issuer.
use super::*;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use reqwest::RequestBuilder;

const API: &str = "https://actors.example/v1alpha1";
const MCP: &str = "https://actors.example/mcp";
const ORIGIN: &str = "https://client.example";
const IDP: &str = "https://issuer.example";

struct Provider {
    jwk: Value,
    header: Header,
    key: EncodingKey,
    time: u64,
}
impl Provider {
    fn new(kid: &str) -> Result<Self> {
        let key = EncodingKey::from_ec_pem(
            KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?
                .serialize_pem()
                .as_bytes(),
        )?;
        let mut jwk = serde_json::to_value(Jwk::from_encoding_key(&key, Algorithm::ES256)?)?;
        jwk["kid"] = json!(kid);
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(kid.into());
        header.typ = Some("at+jwt".into());
        Ok(Self {
            key,
            jwk,
            header,
            time: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        })
    }
    fn feed(&self, revision: u64) -> Value {
        json!({"issuer":IDP,"tenant":"north","revision":revision,"observedAt":self.time,"jwks":{"keys":[self.jwk]},
           "members":[{"subject":"first","actor":"user/customer","role":"requester","groups":["group/assistants"],"validSince":self.time-300},
           {"subject":"second","actor":"user/reviewer","role":"reviewer","groups":[],"validSince":self.time-300}]})
    }
    fn configure(&self, site: &Tenant) -> Result<()> {
        let mut config: Value = serde_json::from_slice(&fs::read(site.path())?)?;
        config["issuer"] = json!({"registration":{"enabled":true,"tenant":"north","issuer":IDP,
            "apiAudience":API,"mcpAudience":MCP,"actorClient":"actor-login","clusterClient":"kubernetes",
            "assuranceContext":"passkey","maxFactAge":240,"maxKeyAge":240,
            "allowedResources":[API,MCP]},"snapshotFile":"feed.json"});
        write(&site.path(), &config)?;
        let path = site.root.join("tls.json");
        let mut tls: Value = serde_json::from_slice(&fs::read(&path)?)?;
        tls["allowedOrigins"] = json!([ORIGIN]);
        write(&path, &tls)?;
        write(&site.root.join("feed.json"), &self.feed(1))
    }
    fn token(&self, subject: &str, audience: Value, scope: &str, strong: bool) -> Result<String> {
        let mut claims = json!({"iss":IDP,"sub":subject,"aud":audience,"iat":self.time,"exp":self.time+600,"jti":"login",
            "client_id":"actor-login","scope":scope,"groups":["group/assistants"],"role":"reviewer"});
        if strong {
            claims["acr"] = json!("passkey");
            claims["amr"] = json!(["webauthn"]);
            claims["auth_time"] = json!(self.time);
        }
        Ok(encode(&self.header, &claims, &self.key)?)
    }
}
async fn response(request: RequestBuilder, expected: u16) -> Result<Value> {
    let r = request.send().await?;
    let status = r.status().as_u16();
    let body = r.json::<Value>().await?;
    assert_eq!(status, expected, "{body}");
    Ok(body)
}
fn mcp(site: &Tenant, name: &str, args: Value) -> RequestBuilder {
    let host = site.base.trim_end_matches("/v1alpha1");
    site.clients["requester"].post(format!("{host}/mcp")).header("origin",ORIGIN)
        .header("mcp-protocol-version","2025-06-18").header("accept","application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}}))
}

#[tokio::test]
async fn tls_and_issuer_must_agree_on_person_audience_scope_and_fresh_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = Tenant::new(dir.path(), "north").await?;
    let provider = Provider::new("one")?;
    provider.configure(&site)?;
    let report = coordinator::preflight(&site.path())?;
    assert_eq!(report["authentication"], "actor-mtls+issuer");
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let post = || {
        site.clients["requester"]
            .post(format!("{}/operations", site.base))
            .json(&site.proposal("dual"))
    };
    let api = provider.token("first", json!(API), "actors.propose", false)?;
    let tools = provider.token("first", json!(MCP), "actors.propose", false)?;
    response(post(), 403).await?;
    response(post().bearer_auth(&api).bearer_auth(&api), 403).await?;
    for token in [
        provider.token("first", json!("kubernetes"), "actors.propose", false)?,
        provider.token("first", json!([API, "kubernetes"]), "actors.propose", false)?,
        provider.token("second", json!(API), "actors.propose", true)?,
        provider.token("first", json!(API), "actors.read", false)?,
        tools.clone(),
    ] {
        response(post().bearer_auth(token), 403).await?;
    }
    let submit = || mcp(&site, "operation_propose", site.proposal("dual"));
    response(submit().bearer_auth(&api), 403).await?;
    response(
        submit().bearer_auth(provider.token("first", json!(MCP), "actors.read", false)?),
        403,
    )
    .await?;
    let rpc = response(submit().bearer_auth(&tools), 200).await?;
    let pending = response(post().bearer_auth(&api), 202).await?;
    assert_eq!(
        rpc["result"]["structuredContent"]["operationId"],
        pending["operationId"]
    );
    let path = format!(
        "{}/requests/{}/decisions",
        site.base,
        pending["operationId"].as_str().unwrap()
    );
    let review = || {
        site.clients["reviewer"]
            .post(&path)
            .json(&json!({"decision":"approve","revision":1,"digest":pending["digest"]}))
    };
    for token in [
        provider.token("second", json!(API), "actors.review", false)?,
        provider.token("second", json!(API), "actors.read", true)?,
        provider.token("first", json!(API), "actors.review", true)?,
        provider.token("second", json!(MCP), "actors.review", true)?,
    ] {
        response(review().bearer_auth(token), 403).await?;
    }
    let strong = provider.token("second", json!(API), "actors.review", true)?;
    let approved = response(review().bearer_auth(&strong), 200).await?;
    assert_eq!(approved["status"], "approved");
    let events = site
        .call("operator", "events", Value::Null, 200)
        .await?
        .to_string();
    assert!(events.contains("issuerSnapshot"));
    for secret in [&tools, &api, &strong] {
        assert!(!events.contains(secret));
    }
    Ok(())
}

#[tokio::test]
async fn revoked_logins_and_keys_cannot_reappear_from_obsolete_or_replaced_feeds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = Tenant::new(dir.path(), "north").await?;
    let first = Provider::new("one")?;
    first.configure(&site)?;
    let file = site.root.join("feed.json");
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let read = |site: &Tenant, token: &str| {
        site.clients["requester"]
            .get(format!("{}/requests", site.base))
            .bearer_auth(token)
    };
    let old = first.token("first", json!(API), "actors.read", false)?;
    response(read(&site, &old), 200).await?;
    let mut revoked = first.feed(2);
    revoked["members"].as_array_mut().unwrap().remove(0);
    write(&file, &revoked)?;
    response(read(&site, &old), 403).await?;
    site.stop().await?;
    write(&file, &first.feed(1))?;
    site.start().await?;
    response(read(&site, &old), 403).await?;
    write(&file, &first.feed(2))?;
    response(read(&site, &old), 403).await?;
    let next = Provider::new("two")?;
    let token = next.token("first", json!(API), "actors.read", false)?;
    write(&file, &next.feed(3))?;
    response(read(&site, &old), 403).await?;
    response(read(&site, &token), 200).await?;
    fs::remove_file(&file)?;
    response(read(&site, &token), 403).await?;
    site.call("operator", "events", Value::Null, 200).await?;
    site.stop().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(site.path())?)?;
    cfg.as_object_mut().unwrap().remove("issuer");
    write(&site.path(), &cfg)?;
    let error = timeout(Duration::from_secs(3), coordinator::run(&site.path()))
        .await?
        .unwrap_err();
    assert!(error.to_string().contains("directory cannot be replaced"));
    Ok(())
}

#[tokio::test]
async fn issuer_preflight_rejects_ambiguous_registration_missing_or_invalid_snapshots() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let site = Tenant::new(dir.path(), "north").await?;
    let provider = Provider::new("one")?;
    provider.configure(&site)?;
    let original: Value = serde_json::from_slice(&fs::read(site.path())?)?;
    for (field, value) in [
        ("clusterClient", json!(API)),
        ("maxFactAge", json!(301)),
        ("tenant", json!("south")),
        ("exchangeClient", json!("unqualified-broker")),
    ] {
        let mut cfg = original.clone();
        cfg["issuer"]["registration"][field] = value;
        write(&site.path(), &cfg)?;
        assert!(coordinator::preflight(&site.path()).is_err(), "{field}");
    }
    write(&site.path(), &original)?;
    for (field, value) in [
        ("/issuer", json!("https://wrong.example")),
        ("/observedAt", json!(provider.time - 300)),
        ("/members/0/actor", json!("user/owner")),
        ("/members/1/subject", json!("first")),
        ("/members/0/role", json!("operator")),
    ] {
        let mut data = provider.feed(1);
        *data.pointer_mut(field).unwrap() = value;
        write(&site.root.join("feed.json"), &data)?;
        assert!(coordinator::preflight(&site.path()).is_err(), "{field}");
    }
    Ok(())
}

#[tokio::test]
async fn group_removal_fences_pending_work_and_ignores_group_claims() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = Tenant::new(dir.path(), "north").await?;
    let provider = Provider::new("one")?;
    provider.configure(&site)?;
    site.start().await?;
    site.enroll(site.invite().await?).await?;
    let route = "actors/support/changes";
    let proposal=site.call("operator",route,json!({
       "change":"proposeGovernance","revision":1,"reason":"duty",
       "amendment":{"type":"sharing","group":"group/assistants","enabled":true,"expiresAt":provider.time+3600}
    }),202).await?;
    // Routine key and feed refresh leaves the reviewed membership alone.
    let current = Provider::new("rotated")?;
    let file = site.root.join("feed.json");
    let mut renewed = current.feed(2);
    renewed["members"] = provider.feed(1)["members"].take();
    write(&file, &renewed)?;
    let review = current.token("second", json!(API), "actors.review actors.read", true)?;
    response(site.clients["reviewer"].post(format!("{}/{route}",site.base)).bearer_auth(&review).json(&json!({
        "change":"reviewGovernance","revision":1,"digest":proposal["digest"],"decision":"approve"
    })),200).await?;
    // Leave just the independently approved group path for this customer.
    site.call("operator",route,json!({"change":"revokeGovernance","revision":2,"reason":"end direct access",
        "amendment":{"type":"grant","principal":"user/customer","right":"mayInvoke","enabled":false}}),200).await?;
    let token = current.token("first", json!(API), "actors.read actors.propose", false)?;
    let propose = |key: &str| {
        site.clients["requester"]
            .post(format!("{}/operations", site.base))
            .bearer_auth(&token)
            .json(&site.proposal(key))
    };
    let pending = response(propose("group-only"), 202).await?;
    let id = pending["operationId"].as_str().unwrap();
    renewed["revision"] = json!(3);
    renewed["members"][0]["groups"] = json!([]);
    write(&file, &renewed)?;
    response(propose("stale-group"), 403).await?;
    let old = response(
        site.clients["reviewer"]
            .get(format!("{}/operations/{id}", site.base))
            .bearer_auth(&review),
        200,
    )
    .await?;
    assert_eq!(old["status"], "cancelled");
    Ok(())
}
