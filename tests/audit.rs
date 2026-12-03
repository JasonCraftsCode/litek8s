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
async fn audit_captures_rejected_request_deadlines() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = options(dir.path())?;
    let addr = start(dir.path(), &options).await?;
    let log = options.audit_log_path.as_deref().unwrap();
    for (id, timeout, expected) in [("invalid-timeout", "bad", 400), ("expired-timeout", "1ns", 504)] {
        let (status, _) = call(&addr, "GET", &format!("{CONFIGMAPS}?timeout={timeout}"), ADMIN, id, "").await?;
        assert_eq!(status, expected);
        let entries = events(log, id)?;
        let stages: Vec<_> = entries.iter().map(|event| event["stage"].as_str().unwrap()).collect();
        assert_eq!(stages, ["RequestReceived", "ResponseComplete"]);
        assert_eq!(entries[1]["responseStatus"]["code"], expected);
    }
    Ok(())
}

#[tokio::test]
async fn audit_json_patches_keep_exact_numeric_tokens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = options(dir.path())?;
    std::fs::write(options.audit_policy_file.as_ref().unwrap(), format!(
        "{POLICY}\n- level: Request\n  verbs: [patch]\n  resources: [{{group: \"\", resources: [pods]}}]\n"
    ))?;
    let addr = start(dir.path(), &options).await?;
    let pods = "/api/v1/namespaces/default/pods";
    let pod = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": "quantities"},
        "spec": {"containers": [{"name": "main", "image": "pause", "resources": {"requests": {"cpu": "1m"}}}]},
    });
    assert_eq!(call(&addr, "POST", pods, ADMIN, "create-quantities", &pod.to_string()).await?.0, 201);
    for (kind, token, payload) in [
        (
            "json", "0.0010000000000000001025",
            r#"[
              {"op":"replace","path":"/spec/containers/0/resources/requests/cpu","value":0.0010000000000000001025}
            ]"#,
        ),
        (
            "merge", "1e400",
            r#"{
              "spec":{"containers":[{"name":"main","image":"pause","resources":{"requests":{"memory":1e400}}}]}
            }"#,
        ),
    ] {
        let request = send(
            &addr, "PATCH", &format!("{pods}/quantities"), &[("Authorization", ADMIN)],
            kind, &format!("application/{kind}-patch+json"), payload,
        ).await?;
        let (status, response) = read_response(request).await?;
        assert_eq!(status, 200, "{response}");
        let log = std::fs::read_to_string(options.audit_log_path.as_ref().unwrap())?;
        let line = log.lines().find(|line| {
            line.contains(&format!(r#""auditID":"{kind}""#)) && line.contains(r#""stage":"ResponseComplete""#)
        }).context("patch completion")?;
        assert!(line.contains(r#""requestObject":"#) && line.contains(token), "{line}");
        serde_json::from_str::<&serde_json::value::RawValue>(line)?;
    }
    Ok(())
}

#[tokio::test]
async fn audit_scale_patches_keep_the_submitted_patch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = options(dir.path())?;
    std::fs::write(options.audit_policy_file.as_ref().unwrap(), format!(
        "{POLICY}\n- level: RequestResponse\n  verbs: [patch]\n  resources: [{{group: apps, resources: [deployments/scale]}}]\n"
    ))?;
    let addr = start(dir.path(), &options).await?;
    let deployments = "/apis/apps/v1/namespaces/default/deployments";
    let deployment = json!({
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web"},
        "spec": {
            "replicas": 1, "selector": {"matchLabels": {"app": "web"}},
            "template": {"metadata": {"labels": {"app": "web"}},
                "spec": {"containers": [{"name": "web", "image": "nginx"}]}}
        }
    });
    assert_eq!(call(&addr, "POST", deployments, ADMIN, "create-scale-target", &deployment.to_string()).await?.0, 201);
    let path = format!("{deployments}/web/scale?fieldManager=audit-fixture&force=true");
    let yaml = "apiVersion: autoscaling/v1\nkind: Scale\nspec:\n  replicas: 3\n";
    let request = send(
        &addr, "PATCH", &path, &[("Authorization", ADMIN)], "scale-apply",
        "application/apply-patch+yaml", yaml,
    ).await?;
    let (status, response) = read_response(request).await?;
    assert_eq!(status, 200, "{response}");
    let patch = events(options.audit_log_path.as_deref().unwrap(), "scale-apply")?
        .into_iter().find(|event| event["stage"] == "ResponseComplete")
        .context("scale patch completion")?;
    assert_eq!(patch["objectRef"]["subresource"], "scale");
    assert_eq!(patch["requestObject"], serde_yaml::from_str::<Value>(yaml)?);
    assert_eq!(patch["responseObject"]["spec"]["replicas"], 3);
    Ok(())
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
        &format!("{CONFIGMAPS}?watch=false;ignored=1&watch=true&watch=false&timeoutSeconds=2"),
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

#[tokio::test]
async fn audit_field_selector_name_extraction_and_oversized_object_retention() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let policy_path = dir.path().join("policy.yaml");
    std::fs::write(
        &policy_path,
        r#"
apiVersion: audit.k8s.io/v1
kind: Policy
rules:
- level: RequestResponse
  resources: [{group: "", resources: [configmaps], resourceNames: [named-cm]}]
- level: RequestResponse
  verbs: [create]
  resources: [{group: "", resources: [configmaps]}]
"#,
    )?;
    let log = dir.path().join("events/audit.jsonl");
    let options = Options {
        audit_policy_file: Some(policy_path),
        audit_log_path: Some(log.clone()),
        audit_log_maxsize: 1,
        ..Default::default()
    };
    let addr = start(dir.path(), &options).await?;

    // Combined requestObject + responseObject exceeds 1 MiB, so responseObject is
    // omitted while requestObject and the audit outcome are retained.
    let medium = json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": "named-cm", "labels": {"app": "web"}},
        "data": {"blob": "a".repeat(600 * 1024)}
    })
    .to_string();
    let (status, response) = call(&addr, "POST", CONFIGMAPS, ADMIN, "oversized-pair", &medium).await?;
    assert_eq!(status, 201, "{response}");
    let pair = events(&log, "oversized-pair")?.pop().unwrap();
    assert_eq!(pair["stage"], "ResponseComplete");
    assert_eq!(pair["responseStatus"]["code"], 201);
    assert_eq!(pair["objectRef"]["name"], "named-cm");
    assert!(pair.get("requestObject").is_some());
    assert!(pair.get("responseObject").is_none());
    assert_eq!(
        pair["annotations"]["audit.litek8s.dev/response-object"],
        "omitted: size limit"
    );

    // Request object alone exceeds 1 MiB, so both objects are omitted while the
    // audit outcome is still retained.
    let huge = json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": "named-cm", "labels": {"app": "web"}},
        "data": {"blob": "b".repeat(1100 * 1024)}
    })
    .to_string();
    let (status, response) = call(
        &addr,
        "PUT",
        &format!("{CONFIGMAPS}/named-cm"),
        ADMIN,
        "oversized-both",
        &huge,
    )
    .await?;
    assert_eq!(status, 200, "{response}");
    let both = events(&log, "oversized-both")?.pop().unwrap();
    assert_eq!(both["stage"], "ResponseComplete");
    assert_eq!(both["responseStatus"]["code"], 200);
    assert_eq!(both["objectRef"]["name"], "named-cm");
    assert!(both.get("requestObject").is_none());
    assert!(both.get("responseObject").is_none());
    assert_eq!(
        both["annotations"]["audit.litek8s.dev/request-object"],
        "omitted: size limit"
    );
    assert_eq!(
        both["annotations"]["audit.litek8s.dev/response-object"],
        "omitted: size limit"
    );

    // Valid multi-term fieldSelector extracts metadata.name for audit rule matching.
    let (status, response) = call(
        &addr,
        "GET",
        &format!("{CONFIGMAPS}?labelSelector=app%20in%28web%29&fieldSelector=metadata.name%3Dnamed-cm%2Cmetadata.namespace%3Ddefault&fieldSelector=metadata.name%3Dmissing"),
        ADMIN,
        "selector-valid",
        "",
    )
    .await?;
    assert_eq!(status, 200, "{response}");
    let matched = events(&log, "selector-valid")?;
    assert_eq!(matched.len(), 2);
    assert_eq!(matched[1]["objectRef"]["name"], "named-cm");
    assert!(response.contains(r#""name":"named-cm""#));

    for (id, query) in [
        ("invalid-field-selector", "fieldSelector=metadata.name%3Dnamed-cm%2Cinvalid"),
        ("invalid-label-selector", "fieldSelector=metadata.name%3Dnamed-cm&labelSelector=%3Dx"),
        ("nonbreaking-space-label-selector", "fieldSelector=metadata.name%3Dnamed-cm&labelSelector=%C2%A0"),
        ("invalid-trailing-set-comma", "fieldSelector=metadata.name%3Dnamed-cm&labelSelector=app%20in%28web%2C%2C%29"),
    ] {
        let (status, _) = call(&addr, "GET", &format!("{CONFIGMAPS}?{query}"), ADMIN, id, "").await?;
        assert_eq!(status, 400, "{id}");
        assert!(events(&log, id)?.is_empty(), "{id}");
    }

    let (status, response) = call(
        &addr,
        "GET",
        &format!("{CONFIGMAPS}?fieldSelector=metadata.name%3Dnamed-cm%20"),
        ADMIN,
        "padded-field-value",
        "",
    )
    .await?;
    assert_eq!(status, 200, "{response}");
    assert!(response.contains(r#""items":[]"#), "{response}");
    assert!(events(&log, "padded-field-value")?.is_empty());

    let (_, metrics) = call(&addr, "GET", "/metrics", ADMIN, "metrics", "").await?;
    assert!(metrics.contains("apiserver_audit_error_total{plugin=\"log\"} 0"));
    Ok(())
}

#[tokio::test]
async fn audit_idle_websocket_log_client_close_emits_response_complete() -> Result<()> {
    use litek8s::kube::agent::hub::AgentHub;
    use litek8s::kube::agent::protocol::{Frame, Message, read_frame, write_frame};

    let dir = tempfile::tempdir()?;
    let policy_path = dir.path().join("policy.yaml");
    std::fs::write(
        &policy_path,
        r#"
apiVersion: audit.k8s.io/v1
kind: Policy
rules:
- level: Metadata
  resources: [{group: "", resources: ["pods/log"]}]
"#,
    )?;
    let log = dir.path().join("events/audit.jsonl");
    let options = Options {
        audit_policy_file: Some(policy_path),
        audit_log_path: Some(log.clone()),
        ..Default::default()
    };

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let tokens = dir.path().join("tokens.csv");
    std::fs::write(&tokens, "fixture-admin-token,fixture-admin,admin-uid,system:masters\n")?;
    let mut state = ApiState::open(None, addr.clone(), false)?;
    state.set_authorization_mode(rbac::Mode::Rbac);
    state.configure_token_auth(&TokenAuthConfig {
        token_file: Some(tokens),
        ..Default::default()
    })?;
    state.configure_audit(&options)?;
    let state = Arc::new(state);
    tokio::spawn(serve_listener(state.clone(), listener));

    // Attach a mock node agent that opens a log stream and stays idle.
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let hub_state = state.clone();
    tokio::spawn(async move {
        let _ = AgentHub::serve_agent(hub_state, server_io, "127.0.0.1".into(), 6443, None).await;
    });
    let (agent_read, mut agent_write) = tokio::io::split(client_io);
    let mut agent_reader = BufReader::new(agent_read);
    let node = json!({
        "apiVersion": "v1",
        "kind": "Node",
        "metadata": {"name": "idle-node"},
        "status": {"conditions": [{"type": "Ready", "status": "True"}]}
    });
    write_frame(
        &mut agent_write,
        &Frame::Control(Message::Hello {
            node,
            features: vec![],
        }),
    )
    .await?;
    let welcome = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut agent_reader)).await??;
    assert!(matches!(welcome, Some(Frame::Control(Message::Welcome { .. }))));
    tokio::spawn(async move {
        while let Ok(Some(frame)) = read_frame(&mut agent_reader).await {
            if let Frame::Control(Message::Logs { stream, .. }) = frame {
                let _ = write_frame(
                    &mut agent_write,
                    &Frame::Data {
                        stream,
                        channel: 1,
                        bytes: hyper::body::Bytes::from_static(b"initial-log\n"),
                    },
                )
                .await;
            }
        }
    });

    let pod = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": "idle-pod"},
        "spec": {
            "nodeName": "idle-node",
            "containers": [{"name": "app", "image": "busybox"}]
        }
    })
    .to_string();
    let (status, response) = call(
        &addr,
        "POST",
        "/api/v1/namespaces/default/pods",
        ADMIN,
        "create-idle-pod",
        &pod,
    )
    .await?;
    assert_eq!(status, 201, "{response}");

    let mut ws = TcpStream::connect(&addr).await?;
    let req = format!(
        "GET /api/v1/namespaces/default/pods/idle-pod/log?follow=true HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Authorization: {ADMIN}\r\n\
         Audit-ID: ws-log-idle\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Protocol: binary.k8s.io\r\n\r\n"
    );
    ws.write_all(req.as_bytes()).await?;
    let mut ws_reader = BufReader::new(ws);
    let mut status_line = String::new();
    ws_reader.read_line(&mut status_line).await?;
    assert!(status_line.starts_with("HTTP/1.1 101"), "{status_line}");
    loop {
        let mut header = String::new();
        ws_reader.read_line(&mut header).await?;
        if header == "\r\n" || header.is_empty() {
            break;
        }
    }

    let stages = || -> Result<Vec<String>> {
        Ok(events(&log, "ws-log-idle")?
            .into_iter()
            .map(|e| e["stage"].as_str().unwrap().to_owned())
            .collect())
    };
    assert_eq!(stages()?, ["RequestReceived", "ResponseStarted"]);

    // Close the idle WebSocket client without any further log output from the node.
    drop(ws_reader);
    tokio::time::timeout(Duration::from_secs(2), async {
        while stages()?.len() != 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert_eq!(
        stages()?,
        ["RequestReceived", "ResponseStarted", "ResponseComplete"]
    );
    Ok(())
}

#[tokio::test]
async fn audit_failed_auth_respects_omit_stages_and_retains_redaction() -> Result<()> {
    for (omit_response_started, expected_count) in [(true, 0), (false, 1)] {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let omit = if omit_response_started {
            "omitStages: [ResponseStarted]\n"
        } else {
            ""
        };
        std::fs::write(
            &policy_path,
            format!(
                "apiVersion: audit.k8s.io/v1\nkind: Policy\n{omit}rules:\n- level: RequestResponse\n  resources: [{{group: \"\", resources: [secrets]}}]\n"
            ),
        )?;
        let log = dir.path().join("events/audit.jsonl");
        let options = Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log.clone()),
            ..Default::default()
        };
        let addr = start(dir.path(), &options).await?;
        let (status, _) = call(
            &addr,
            "POST",
            SECRETS,
            "Bearer bad-secret-token-value",
            "auth-fail",
            &secret("never-logged"),
        )
        .await?;
        assert_eq!(status, 401);
        let logged = events(&log, "auth-fail")?;
        assert_eq!(logged.len(), expected_count, "{logged:?}");
        if let Some(event) = logged.first() {
            assert_eq!(event["stage"], "ResponseStarted");
            assert_eq!(event["responseStatus"]["code"], 401);
            // Stock Metadata records Failure/Unauthorized/401 and, at
            // RequestResponse, the 401 Status object. This payload is the
            // local attempt summary; the credential value stays out of the log.
            assert_eq!(
                event["responseStatus"]["message"],
                "Authentication failed, attempted: bearer"
            );
            assert!(event.get("requestObject").is_none());
            assert!(event.get("responseObject").is_none());
        }
        let raw = std::fs::read_to_string(&log)?;
        assert!(!raw.contains("bad-secret-token-value"));
        assert!(!raw.contains(SECRET));
    }
    Ok(())
}

#[tokio::test]
async fn audit_form_log_follow_uses_the_parsed_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let policy_path = dir.path().join("policy.yaml");
    std::fs::write(
        &policy_path,
        r#"
apiVersion: audit.k8s.io/v1
kind: Policy
rules:
- level: Metadata
  nonResourceURLs: ["/litek8s/v1/logs*"]
"#,
    )?;
    let log = dir.path().join("events/audit.jsonl");
    let options = Options {
        audit_policy_file: Some(policy_path),
        audit_log_path: Some(log.clone()),
        ..Default::default()
    };
    let addr = start(dir.path(), &options).await?;
    let stages = |id: &str| -> Result<Vec<String>> {
        Ok(events(&log, id)?
            .into_iter()
            .map(|event| event["stage"].as_str().unwrap().to_owned())
            .collect())
    };

    // Empty query follow falls through to the form body. Observability is off,
    // so the handler returns 404; a follow still records ResponseStarted.
    let (status, _) = read_response(
        send(
            &addr,
            "POST",
            "/litek8s/v1/logs?follow=",
            &[("Authorization", ADMIN)],
            "form-follow",
            "application/x-www-form-urlencoded",
            &format!("follow=true&grep={SECRET}"),
        )
        .await?,
    )
    .await?;
    assert_eq!(status, 404);
    assert_eq!(
        stages("form-follow")?,
        ["RequestReceived", "ResponseStarted", "ResponseComplete"]
    );

    // A nonempty query value wins over the form.
    let (status, _) = read_response(
        send(
            &addr,
            "POST",
            "/litek8s/v1/logs?follow=false",
            &[("Authorization", ADMIN)],
            "query-wins",
            "application/x-www-form-urlencoded",
            "follow=true",
        )
        .await?,
    )
    .await?;
    assert_eq!(status, 404);
    assert_eq!(
        stages("query-wins")?,
        ["RequestReceived", "ResponseComplete"]
    );

    // Repeated query values still follow the first nonempty one.
    let (status, _) = call(
        &addr,
        "GET",
        "/litek8s/v1/logs?follow=true&follow=false",
        ADMIN,
        "query-repeated",
        "",
    )
    .await?;
    assert_eq!(status, 404);
    assert_eq!(
        stages("query-repeated")?,
        ["RequestReceived", "ResponseStarted", "ResponseComplete"]
    );
    let raw = std::fs::read_to_string(&log)?;
    assert!(!raw.contains(SECRET));
    Ok(())
}

#[tokio::test]
async fn audit_single_term_name_matches_stock_path_segments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let policy_path = dir.path().join("policy.yaml");
    std::fs::write(
        &policy_path,
        r#"
apiVersion: audit.k8s.io/v1
kind: Policy
rules:
- level: Metadata
  resources: [{group: "", resources: [configmaps], resourceNames: ["a=b"]}]
- level: Metadata
  resources: [{group: "", resources: [configmaps], resourceNames: ["a/b", ".", "..", "a%b"]}]
"#,
    )?;
    let log = dir.path().join("events/audit.jsonl");
    let options = Options {
        audit_policy_file: Some(policy_path),
        audit_log_path: Some(log.clone()),
        ..Default::default()
    };
    let addr = start(dir.path(), &options).await?;

    let (status, response) = call(
        &addr,
        "GET",
        &format!("{CONFIGMAPS}?fieldSelector=metadata.name%3Da%5C%3Db"),
        ADMIN,
        "escaped-equals",
        "",
    )
    .await?;
    assert_eq!(status, 200, "{response}");
    let matched = events(&log, "escaped-equals")?;
    assert!(!matched.is_empty());
    assert!(
        matched
            .iter()
            .all(|event| event["objectRef"]["name"] == "a=b")
    );

    for (id, selector) in [
        ("slash-name", "metadata.name%3Da%2Fb"),
        ("dot-name", "metadata.name%3D."),
        ("dotdot-name", "metadata.name%3D.."),
        ("percent-name", "metadata.name%3Da%25b"),
    ] {
        let (status, _) = call(
            &addr,
            "GET",
            &format!("{CONFIGMAPS}?fieldSelector={selector}"),
            ADMIN,
            id,
            "",
        )
        .await?;
        assert_eq!(status, 200, "{id}");
        assert!(events(&log, id)?.is_empty(), "{id}");
    }
    Ok(())
}
