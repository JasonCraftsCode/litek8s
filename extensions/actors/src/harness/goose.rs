//! Capture the first real Goose provider request before allowing any model
//! response. Qualification of every broader profile requires this empty one.
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{net::TcpListener, process::Command, sync::mpsc, time::timeout};

// Signed Goose.app/Contents/Resources/bin/goose, release v1.64.0 darwin-arm64.
// The standalone tarball has only an ad-hoc signature on this platform.
const SIGNED: &str = "e1680d8719b5ea570a7569a39a2b64db9b747851cca4041938f220b88b0a44a7";
const REQUIREMENT: &str = r#"-R=anchor apple generic and identifier "goose" and certificate leaf[subject.OU] = "5N2JF58U87""#;
const PROFILE: &str = r#"(version 1)
(allow default)
(deny process-fork)
(deny network*)
(deny file-write*)
(deny file-read* (subpath "/Users") (subpath "/Volumes"))
(allow file-write* (subpath (param "WORK")) (literal "/dev/null"))
(allow file-read* (subpath (param "WORK")))
"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model: String,
    messages: Vec<Value>,
    #[serde(default)]
    tools: Vec<Value>,
    tool_choice: Option<String>,
    stream: bool,
    stream_options: Value,
}

fn inspect(bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= 65536, "oversize_provider_request");
    let request: Request = serde_json::from_slice(bytes)?;
    ensure!(
        request.model == "code-review"
            && request.stream
            && request.stream_options == json!({"include_usage":true})
            && request.tool_choice.as_deref().is_none_or(|v| v == "auto")
            && request.messages.len() == 2
            && request.messages[0]["role"] == "system"
            && request.messages[1]["role"] == "user",
        "goose_provider_mismatch"
    );
    let names = request
        .tools
        .iter()
        .map(|t| {
            let name = t["function"]["name"]
                .as_str()
                .context("unrecognized_hosted_tool")?;
            ensure!(
                t["type"] == "function"
                    && !name.is_empty()
                    && name.len() <= 128
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "unrecognized_provider_tool"
            );
            Ok(name.to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    // This command is only a preflight. An empty result would still require
    // all other contract and isolation cases before proceeding to live use.
    Ok(
        json!({"adapter":"goose@1","upstream":"1.64.0","expectedTools":[],
        "observedTools":names,"requestSha256":hex::encode(Sha256::digest(bytes)),
        "result":if names.is_empty(){"preflight-only"}else{"unavailable"},
        "reason":if names.is_empty(){"remaining_checks_required"}else{"unapproved_model_tools"},
        "modelCalls":0,"liveModel":false,"siteQualified":false}),
    )
}

#[derive(Clone)]
struct Probe {
    authorization: String,
    captured: mpsc::Sender<Bytes>,
}

async fn receive(State(probe): State<Probe>, headers: HeaderMap, body: Bytes) -> Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&probe.authorization) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Never release even a scripted completion to an unqualified profile.
    let _ = probe.captured.try_send(body);
    StatusCode::FORBIDDEN.into_response()
}

async fn capture(root: &Path) -> Result<Value> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("local_probe_entropy"))?;
    let token = hex::encode(nonce);
    let (tx, mut rx) = mpsc::channel(1);
    let fixture=Router::new()
        .route("/v1/models",get(||async{axum::Json(json!({"object":"list","data":[{"id":"code-review","object":"model","created":1,"owned_by":"fixture"}]}))}))
        .route("/v1/chat/completions",post(receive))
        .layer(DefaultBodyLimit::max(65536))
        .with_state(Probe{authorization:format!("Bearer {token}"),captured:tx});
    let work = root.join("work");
    fs::create_dir(&work)?;
    let rule = format!(
        "{PROFILE}\n(allow network-outbound (remote ip \"localhost:{}\"))",
        address.port()
    );
    let mut child = Command::new("/usr/bin/sandbox-exec")
        .current_dir(&work)
        .env_clear()
        .env("HOME", &work)
        .env("TMPDIR", &work)
        .env("XDG_CONFIG_HOME", &work)
        .env("XDG_DATA_HOME", &work)
        .env("XDG_CACHE_HOME", &work)
        .env("GOOSE_DISABLE_KEYRING", "1")
        .env("GOOSE_DISABLE_SESSION_NAMING", "true")
        .env("GOOSE_TELEMETRY_ENABLED", "false")
        .env("GOOSE_TELEMETRY_OFF", "1")
        .env("GOOSE_MODEL", "code-review")
        .env("GOOSE_PROVIDER", "openai")
        .env("OPENAI_HOST", format!("http://{address}"))
        .env("OPENAI_BASE_URL", format!("http://{address}/v1"))
        .env("OPENAI_API_KEY", token)
        .args(["-p", &rule, "-D", &format!("WORK={}", work.display())])
        .arg(root.join("goose"))
        .args([
            "run",
            "--no-profile",
            "--no-session",
            "--max-turns",
            "1",
            "--provider",
            "openai",
            "--model",
            "code-review",
            "--quiet",
            "--text",
            "Review the approved files.",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let server = tokio::spawn(async move { axum::serve(listener, fixture).await });
    let result = timeout(Duration::from_secs(15), rx.recv()).await;
    // Close the process before freeing its sole permitted destination.
    child.kill().await?;
    server.abort();
    let _ = server.await;
    inspect(
        &result
            .context("goose_probe_timeout")?
            .context("missing_goose_request")?,
    )
}

/// Only accept the exact enrolled signed binary. Never target the operator's
/// home, launch installed extensions, or fall back to another adapter.
pub fn trial(goose: &Path, goose_sha256: &str) -> Result<Value> {
    ensure!(
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        "unsupported_goose_platform"
    );
    ensure!(
        goose.is_absolute() && goose.is_file() && goose_sha256 == SIGNED,
        "unapproved_goose_version"
    );
    let mut bytes = Vec::new();
    File::open(goose)?
        .take(192 * 1024 * 1024)
        .read_to_end(&mut bytes)?;
    ensure!(
        hex::encode(Sha256::digest(&bytes)) == SIGNED,
        "goose_pin_mismatch"
    );
    let temp = tempfile::Builder::new()
        .prefix("actors-goose-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let root = temp.path().canonicalize()?;
    let binary = root.join("goose");
    fs::write(&binary, bytes)?;
    fs::set_permissions(&binary, Permissions::from_mode(0o500))?;
    let ok = std::process::Command::new("/usr/bin/codesign")
        .env_clear()
        .current_dir(&root)
        .args(["--verify", "--strict", REQUIREMENT])
        .arg(&binary)
        .status()?;
    ensure!(ok.success(), "untrusted_goose_signer");
    let mut output = std::thread::scope(|s| {
        s.spawn(|| -> Result<Value> {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(capture(&root))
        })
        .join()
    })
    .map_err(|_| anyhow::anyhow!("goose_controller_failed"))??;
    temp.close()?;
    output["executableSha256"] = json!(SIGNED);
    output["cleanup"] = json!("confirmed");
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_skill_denies_even_the_empty_profile() -> Result<()> {
        let mut body = json!({"model":"code-review","messages":[{"role":"system"},{"role":"user"}],
            "tools":[{"type":"function","function":{"name":"load_skill"}}],"stream":true,
            "tool_choice":"auto","stream_options":{"include_usage":true}});
        let report = inspect(&serde_json::to_vec(&body)?)?;
        assert_eq!(report["result"], "unavailable");
        assert_eq!(report["observedTools"], json!(["load_skill"]));
        assert_eq!(report["modelCalls"], 0);
        body["tools"] = json!([]);
        assert_eq!(
            inspect(&serde_json::to_vec(&body)?)?["siteQualified"],
            false
        );
        body["web_search"] = json!(true);
        assert!(inspect(&serde_json::to_vec(&body)?).is_err());
        assert!(trial(Path::new("goose"), SIGNED).is_err());
        Ok(())
    }
}
