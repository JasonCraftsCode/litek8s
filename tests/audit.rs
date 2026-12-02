//! Audit policy, request lifecycle, and sink failure through the HTTP listener.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use litek8s::kube::audit::{Mode, Options};
use litek8s::kube::token_auth::TokenAuthConfig;
use litek8s::kube::{ApiState, rbac, serve_listener};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const SECRETS: &str = "/api/v1/namespaces/default/secrets";
const CONFIGMAPS: &str = "/api/v1/namespaces/default/configmaps";
const SECRET: &str = "synthetic-value-must-stay-out-of-the-log";
const ADMIN: &str = "Bearer fixture-admin-token";
const POLICY: &str = r#"
apiVersion: audit.k8s.io/v1
kind: Policy
omitManagedFields: true
rules:
- level: Metadata
  resources: [{group: "", resources: [secrets]}]
- level: Request
  verbs: [patch]
  resources: [{group: "", resources: [configmaps]}]
  omitStages: [RequestReceived]
- level: RequestResponse
  resources: [{group: "", resources: [configmaps]}]
- level: RequestResponse
  nonResourceURLs: [/version]
  omitStages: [RequestReceived]
"#;

async fn start(dir: &Path, options: &Options) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let tokens = dir.join("tokens.csv");
    std::fs::write(
        &tokens,
        "fixture-admin-token,fixture-admin,admin-uid,system:masters\nfixture-reader-token,fixture-reader,reader-uid\n",
    )?;
    let mut state = ApiState::open(None, addr.clone(), false)?;
    state.set_authorization_mode(rbac::Mode::Rbac);
    state.configure_token_auth(&TokenAuthConfig {
        token_file: Some(tokens),
        ..Default::default()
    })?;
    state.configure_audit(options)?;
    tokio::spawn(serve_listener(Arc::new(state), listener));
    Ok(addr)
}

fn options(dir: &Path) -> Result<Options> {
    let policy = dir.join("policy.yaml");
    std::fs::write(&policy, POLICY)?;
    Ok(Options {
        audit_policy_file: Some(policy),
        audit_log_path: Some(dir.join("events/audit.jsonl")),
        ..Default::default()
    })
}

async fn send(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    id: &str,
    content_type: &str,
    body: &str,
) -> Result<BufReader<TcpStream>> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nUser-Agent: audit-fixture\r\n\
         Audit-ID: {id}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n",
        body.len(),
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await?;
    Ok(BufReader::new(stream))
}

async fn call(
    addr: &str,
    method: &str,
    path: &str,
    auth: &str,
    id: &str,
    body: &str,
) -> Result<(u16, String)> {
    let stream = send(
        addr,
        method,
        path,
        &[("Authorization", auth)],
        id,
        "application/json",
        body,
    )
    .await?;
    read_response(stream).await
}

async fn read_response(mut stream: BufReader<TcpStream>) -> Result<(u16, String)> {
    let mut status = String::new();
    stream.read_line(&mut status).await?;
    let mut remainder = String::new();
    stream.read_to_string(&mut remainder).await?;
    Ok((
        status
            .split_whitespace()
            .nth(1)
            .context("HTTP status")?
            .parse()?,
        remainder,
    ))
}

fn events(path: &Path, id: &str) -> Result<Vec<Value>> {
    Ok(std::fs::read_to_string(path)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?
        .into_iter()
        .filter(|event| event["auditID"] == id)
        .collect())
}

fn secret(name: &str) -> String {
    json!({"apiVersion":"v1", "kind":"Secret", "metadata":{"name":name}, "stringData":{"private":SECRET}}).to_string()
}

#[tokio::test]
async fn audit_secret_writes_and_actors_without_request_or_response_bodies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = options(dir.path())?;
    let addr = start(dir.path(), &options).await?;
    let log = options.audit_log_path.as_deref().unwrap();
    let payload = secret("audit-secret");

    for (id, auth, code) in [
        ("create", ADMIN, 201),
        ("duplicate", ADMIN, 409),
        ("denied", "Bearer fixture-reader-token", 403),
        ("invalid-token", "Bearer bad-token", 401),
        ("impersonated", ADMIN, 403),
    ] {
        let mut headers = vec![("Authorization", auth)];
        if id == "impersonated" {
            headers.push(("Impersonate-User", "another-user"));
        }
        let request = send(
            &addr,
            "POST",
            SECRETS,
            &headers,
            id,
            "application/json",
            &payload,
        )
        .await?;
        let (status, response) = read_response(request).await?;
        assert_eq!(status, code, "{response}");
        assert!(
            response
                .to_ascii_lowercase()
                .contains(&format!("audit-id: {id}\r\n"))
        );
        let events = events(log, id)?;
        assert_eq!(events.len(), if code == 401 { 1 } else { 2 }, "{events:?}");
        let completed = events.last().unwrap();
        if code == 401 {
            assert_eq!(completed["stage"], "ResponseStarted");
            assert_eq!(
                completed["responseStatus"]["message"],
                "Authentication failed, attempted: bearer"
            );
        } else {
            assert_eq!(completed["stage"], "ResponseComplete");
        }
        assert_eq!(completed["responseStatus"]["code"], code);
        assert_eq!(completed["apiVersion"], "audit.k8s.io/v1");
        assert_eq!(completed["kind"], "Event");
        assert_eq!(completed["sourceIPs"], json!(["127.0.0.1"]));
        assert_eq!(completed["userAgent"], "audit-fixture");
        assert_eq!(completed["objectRef"]["resource"], "secrets");
        assert_eq!(completed["objectRef"]["namespace"], "default");
        assert_eq!(completed["verb"], "create");
        if code != 401 {
            let received = &events[0];
            assert_eq!(received["stage"], "RequestReceived");
            assert_eq!(
                received["requestReceivedTimestamp"],
                received["stageTimestamp"]
            );
            assert_eq!(
                received["requestReceivedTimestamp"],
                completed["requestReceivedTimestamp"]
            );
            assert!(received.get("responseStatus").is_none());
            assert!(completed["stageTimestamp"].as_str() >= received["stageTimestamp"].as_str());
        }
        for event in &events {
            assert_eq!(event["level"], "Metadata");
            assert!(event.get("requestObject").is_none() && event.get("responseObject").is_none());
        }
    }
    let created = events(log, "create")?.pop().unwrap();
    assert_eq!(created["user"]["username"], "fixture-admin");
    assert_eq!(created["user"]["uid"], "admin-uid");
    assert_eq!(created["objectRef"]["name"], "audit-secret");
    let conflict = events(log, "duplicate")?.pop().unwrap();
    assert_eq!(conflict["responseStatus"]["reason"], "AlreadyExists");
    let denied = events(log, "denied")?.pop().unwrap();
    assert_eq!(denied["user"]["username"], "fixture-reader");
    assert_eq!(
        denied["annotations"]["authorization.k8s.io/decision"],
        "forbid"
    );
    let impersonated = events(log, "impersonated")?.pop().unwrap();
    assert_eq!(impersonated["user"]["username"], "fixture-admin");
    assert_eq!(impersonated["impersonatedUser"]["username"], "another-user");
    let patch_path = format!("{SECRETS}/audit-secret");
    let mut response = send(
        &addr,
        "PATCH",
        &patch_path,
        &[("Authorization", ADMIN)],
        "secret-patch",
        "application/merge-patch+json",
        &json!({"stringData":{"private":SECRET}}).to_string(),
    )
    .await?;
    let mut reply = String::new();
    response.read_to_string(&mut reply).await?;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert_eq!(
        events(log, "secret-patch")?.last().unwrap()["objectRef"]["name"],
        "audit-secret"
    );
    let log = std::fs::read_to_string(log)?;
    assert!(
        !log.contains(SECRET)
            && !log.contains("fixture-admin-token")
            && !log.contains("requestObject")
            && !log.contains("responseObject")
    );
    Ok(())
}

#[tokio::test]
async fn audit_policy_levels_and_watch_lifecycle() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = options(dir.path())?;
    let addr = start(dir.path(), &options).await?;
    let log = options.audit_log_path.as_deref().unwrap();
    let body = json!({
        "apiVersion":"v1", "kind":"ConfigMap", "metadata":{"name":"audited","managedFields":[]}, "data":{"key":"first"}
    }).to_string();
    let (status, response) = call(
        &addr,
        "POST",
        &format!("{CONFIGMAPS}?fieldManager=fixture"),
        ADMIN,
        "cm-create",
        &body,
    )
    .await?;
    assert_eq!(status, 201, "{response}");
    let completed = events(log, "cm-create")?.pop().unwrap();
    assert_eq!(completed["requestObject"]["data"]["key"], "first");
    assert_eq!(completed["responseObject"]["data"]["key"], "first");
    for object in [&completed["requestObject"], &completed["responseObject"]] {
        assert!(object["metadata"].get("managedFields").is_none());
    }

    let patch = r#"[{"op":"replace","path":"/data/key","value":"updated"}]"#;
    let mut response = send(
        &addr,
        "PATCH",
        &format!("{CONFIGMAPS}/audited"),
        &[("Authorization", ADMIN)],
        "cm-patch",
        "application/json-patch+json",
        patch,
    )
    .await?;
    let mut reply = String::new();
    response.read_to_string(&mut reply).await?;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let events_for_patch = events(log, "cm-patch")?;
    assert_eq!(events_for_patch.len(), 1);
    assert_eq!(
        events_for_patch[0]["requestObject"],
        serde_json::from_str::<Value>(patch)?
    );
    assert!(events_for_patch[0].get("responseObject").is_none());

    let (status, _) = call(&addr, "GET", "/version", "", "version", "").await?;
    assert_eq!(status, 200);
    let version = &events(log, "version")?[0];
    assert!(version.get("objectRef").is_none() && version.get("responseObject").is_none());
    let (_, response) = call(&addr, "GET", "/healthz", "", "", "").await?;
    assert!(response.to_ascii_lowercase().contains("audit-id: "));
    assert!(!std::fs::read_to_string(log)?.contains("/healthz"));

    let mut watch = send(
        &addr,
        "GET",
        &format!("{CONFIGMAPS}?watch=true&timeoutSeconds=2"),
        &[("Authorization", ADMIN)],
        "watch",
        "application/json",
        "",
    )
    .await?;
    let mut status = String::new();
    tokio::time::timeout(Duration::from_secs(1), watch.read_line(&mut status)).await??;
    assert!(status.starts_with("HTTP/1.1 200"));
    let read_watch = || -> Result<Vec<String>> {
        Ok(events(log, "watch")?
            .into_iter()
            .map(|event| {
                assert_eq!(event["verb"], "watch");
                assert!(event.get("responseObject").is_none());
                event["stage"].as_str().unwrap().to_owned()
            })
            .collect())
    };
    assert_eq!(read_watch()?, ["RequestReceived", "ResponseStarted"]);
    watch.read_to_end(&mut Vec::new()).await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while read_watch()?.len() != 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert_eq!(
        read_watch()?,
        ["RequestReceived", "ResponseStarted", "ResponseComplete"]
    );
    Ok(())
}

#[tokio::test]
async fn audit_sink_rotation_failure_modes_and_recovery() -> Result<()> {
    for (mode, expected) in [(Mode::Blocking, 201), (Mode::BlockingStrict, 500)] {
        let dir = tempfile::tempdir()?;
        let mut options = options(dir.path())?;
        options.audit_log_mode = mode;
        options.audit_log_maxsize = 1;
        options.audit_log_maxbackup = 1;
        let log = options.audit_log_path.as_deref().unwrap();
        let log_dir = log.parent().unwrap();
        std::fs::create_dir(log_dir)?;
        std::fs::write(log, format!("\"{}\"\n", "x".repeat(1024 * 1024 - 3)))?;
        let addr = start(dir.path(), &options).await?;
        // Force rotation to fail on the rename, independently of effective
        // permissions (the tests also run as root).
        let moved = dir.path().join("moved");
        std::fs::rename(log_dir, &moved)?;
        let (code, _) = call(
            &addr,
            "POST",
            SECRETS,
            ADMIN,
            "sink-fail",
            &secret("failed-sink"),
        )
        .await?;
        assert_eq!(code, expected, "{mode:?}");
        let (code, _) = call(
            &addr,
            "GET",
            &format!("{SECRETS}/failed-sink"),
            ADMIN,
            "verify",
            "",
        )
        .await?;
        assert_eq!(code, if mode == Mode::Blocking { 200 } else { 500 });
        std::fs::rename(moved, log_dir)?;
        let (code, _) = call(
            &addr,
            "POST",
            SECRETS,
            ADMIN,
            "sink-recovered",
            &secret("recovered-sink"),
        )
        .await?;
        assert_eq!(code, 201);
        assert_eq!(events(log, "sink-recovered")?.len(), 2);
        assert_eq!(std::fs::read_dir(log_dir)?.count(), 2);
        assert!(!std::fs::read_to_string(log)?.contains(SECRET));
        let (code, _) = call(
            &addr,
            "GET",
            &format!("{SECRETS}/failed-sink"),
            ADMIN,
            "stored",
            "",
        )
        .await?;
        assert_eq!(code, if mode == Mode::Blocking { 200 } else { 404 });
        let (_, metrics) = call(&addr, "GET", "/metrics", ADMIN, "metrics", "").await?;
        assert!(metrics.contains(&format!(
            "apiserver_audit_requests_rejected_total {}",
            if mode == Mode::BlockingStrict { 2 } else { 0 }
        )));
        assert!(metrics.contains(&format!(
            "apiserver_audit_error_total{{plugin=\"log\"}} {}",
            if mode == Mode::BlockingStrict { 2 } else { 4 }
        )));
    }
    Ok(())
}
