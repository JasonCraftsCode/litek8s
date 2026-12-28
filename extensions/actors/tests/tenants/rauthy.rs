//! Private IPC from the isolated Rauthy exercise. Access tokens live only in
//! memory. The same actor journal stays online across provider-only restores.
use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

const API: &str = "https://actors.example/v1alpha1";
const MCP: &str = "https://actors.example/mcp";
const CLUSTER: &str = "https://kubernetes.example";
const ISSUER: &str = "https://localhost:8443/auth/v1/";
const CUSTOMER: &str = "StableUser00000000000001";
const REVIEWER: &str = "StableUser00000000000002";

async fn api(request: reqwest::RequestBuilder, token: &str, expected: u16) -> Result<Value> {
    let response = request.bearer_auth(token).send().await?;
    ensure!(
        response
            .headers()
            .get("x-actor-tls-group")
            .is_some_and(|v| v == "X25519MLKEM768"),
        "unexpected actor HTTP key exchange"
    );
    ensure!(
        response.status().as_u16() == expected,
        "actor HTTP {} expected {expected}",
        response.status()
    );
    Ok(response.json().await?)
}
fn mcp(site: &Tenant) -> reqwest::RequestBuilder {
    let host = site.base.trim_end_matches("/v1alpha1");
    site.clients["requester"].post(format!("{host}/mcp")).header("origin","https://client.example")
        .header("mcp-protocol-version","2025-06-18").header("accept","application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"operation_propose","arguments":site.proposal("one-key")}}))
}
fn configure(site: &Tenant) -> Result<()> {
    let mut config: Value = serde_json::from_slice(&fs::read(site.path())?)?;
    let mut issuer: Value =
        serde_json::from_slice(include_bytes!("../../policies/issuer.example.json"))?;
    issuer["registration"]["issuer"] = json!(ISSUER);
    issuer["registration"]["scopeFormat"] = json!("colon");
    issuer["registration"]["maxFactAge"] = json!(120);
    issuer["registration"]["maxKeyAge"] = json!(120);
    config["issuer"] = issuer;
    write(&site.path(), &config)?;
    let path = site.root.join("tls.json");
    let mut tls: Value = serde_json::from_slice(&fs::read(&path)?)?;
    tls["allowedOrigins"] = json!(["https://client.example"]);
    tls["tlsProfile"] = json!("hybridOnly");
    write(&path, &tls)
}

#[tokio::test]
async fn isolated_lifecycle() -> Result<()> {
    let socket = std::env::var_os("LITEK8S_ACTOR_TRIAL_SOCKET")
        .context("use trials/identity/lab.py to run the Rauthy test")?;
    let mut ipc = BufReader::new(UnixStream::connect(socket).await?);
    let dir = tempfile::tempdir()?;
    let mut site = Tenant::new(dir.path(), "north").await?;
    configure(&site)?;
    let source = site.root.join("issuer-state.json");
    let mut last_token = String::new();
    let mut initial = Value::Null;
    let mut owners = Value::Null;
    let mut backup = Value::Null;
    for (i, phase) in [
        "embedded",
        "migration",
        "restart-0",
        "restart-1",
        "revoked",
        "restore-hold",
        "reconciled",
    ]
    .into_iter()
    .enumerate()
    {
        let mut line = String::new();
        let size = timeout(Duration::from_secs(120), ipc.read_line(&mut line)).await??;
        ensure!(
            (1..=524288).contains(&size),
            "missing or oversized trial package"
        );
        let sample: Value = serde_json::from_str(&line)?;
        ensure!(sample["phase"] == phase, "out-of-order trial stage");
        if phase == "restore-hold" {
            // An older provider image retains the removed group. Neither
            // stale data nor an interrupted feed can revive its permissions.
            let get = || site.clients["requester"].get(format!("{}/requests", site.base));
            fs::remove_file(&source)?;
            api(get(), &last_token, 403).await?;
            write(&source, &backup)?;
            api(get(), &last_token, 403).await?;
            site.call("operator", "events", Value::Null, 200).await?;
        } else {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let active = !matches!(phase, "revoked" | "reconciled");
            let groups = if active {
                json!(["group/assistants"])
            } else {
                json!([])
            };
            ensure!(
                sample["groups"]
                    == if active {
                        json!(["assistants"])
                    } else {
                        json!([])
                    },
                "foreign membership"
            );
            let feed = json!({"issuer":ISSUER,"tenant":"north","revision":i+1,"observedAt":now,"jwks":sample["jwks"],
                "members":[{"subject":CUSTOMER,"actor":"user/customer","role":"requester","groups":groups,"validSince":1},
                           {"subject":REVIEWER,"actor":"user/reviewer","role":"reviewer","groups":[],"validSince":1}]});
            write(&source, &feed)?;
            if phase == "restart-1" {
                backup = feed.clone();
            }
            if i == 0 {
                site.start().await?;
                site.enroll(site.invite().await?).await?;
                owners = site
                    .call("operator", "integrations", Value::Null, 200)
                    .await?["owners"]
                    .clone();
            }
            let token = |name: &str| {
                sample["credentials"][name]
                    .as_str()
                    .context("missing test token")
            };
            let actor = token(&format!("actor-login:{API}"))?;
            let tools = token(&format!("actor-login:{MCP}"))?;
            let submit = || {
                site.clients["requester"]
                    .post(format!("{}/operations", site.base))
                    .json(&site.proposal("one-key"))
            };
            for forbidden in [
                tools,
                token(&format!("kubernetes:{CLUSTER}"))?,
                token("id")?,
                token("unsupported")?,
                token(&format!("machine:{API}"))?,
            ] {
                api(submit(), forbidden, 403).await?;
            }
            for forbidden in [
                actor,
                token(&format!("kubernetes:{CLUSTER}"))?,
                token("unsupported-mcp")?,
                token(&format!("machine:{MCP}"))?,
            ] {
                api(mcp(&site), forbidden, 403).await?;
            }
            let oversized = format!("abc.{}.sig", "a".repeat(16384));
            for request in [submit(), mcp(&site)] {
                ensure!(
                    request.bearer_auth(&oversized).send().await?.status() == 431,
                    "oversized header accepted"
                );
            }
            let op = api(submit(), actor, if active { 202 } else { 200 }).await?;
            if i == 0 {
                initial = op.clone();
            }
            let rpc = api(mcp(&site), tools, 200).await?;
            ensure!(
                op["operationId"] == initial["operationId"]
                    && op["digest"] == initial["digest"]
                    && rpc["result"]["structuredContent"]["operationId"] == initial["operationId"],
                "operation identity changed in {phase}"
            );
            ensure!(
                op["status"] == if active { "pending" } else { "cancelled" },
                "unexpected actor status in {phase}"
            );
            let id = initial["operationId"]
                .as_str()
                .context("missing operation")?;
            let review = || {
                site.clients["reviewer"]
                    .post(format!("{}/requests/{id}/decisions", site.base))
                    .json(&json!({"decision":"approve","revision":1,"digest":initial["digest"]}))
            };
            // The pinned release emits generic MFA and no WebAuthn ACR.
            // Do not silently turn it into a successful step-up.
            api(review(), token(&format!("reviewer:{API}"))?, 403).await?;
            api(review(), token(&format!("machine:{API}"))?, 403).await?;
            let view = site
                .call("operator", "integrations", Value::Null, 200)
                .await?;
            ensure!(
                view["owners"] == owners && view["dispatch"] == false,
                "actor enrollment changed"
            );
            last_token = actor.to_owned();
        }
        ipc.get_mut().write_all(b"verified\n").await?;
    }
    site.stop().await?;
    Ok(())
}
