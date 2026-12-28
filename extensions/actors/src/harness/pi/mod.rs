//! Native, operator-pinned Pi SDK trial with a private scripted provider.
//! Never used for user inputs or to admit a worker image to a site.
mod inventory;
use super::*;
use inventory::Installation;
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

pub fn trial(
    node: &Path,
    sdk: &Path,
    node_sha256: Option<&str>,
    sdk_sha256: Option<&str>,
) -> Result<Value> {
    let installed = Installation::stage(node, sdk)?;
    let mut output = json!({"sdk":"pi@1.12.0","nodeSha256":installed.node,"sdkSha256":installed.sdk,
        "executed":false,"siteQualified":false,"liveModel":false});
    if node_sha256.is_none() && sdk_sha256.is_none() {
        return Ok(output);
    }
    ensure!(
        node_sha256 == Some(&installed.node) && sdk_sha256 == Some(&installed.sdk),
        "installation_pin_mismatch"
    );
    ensure!(cfg!(target_os = "macos"), "missing_macos_process_sandbox");
    let results = std::thread::scope(|scope| {
        scope
            .spawn(|| -> Result<Vec<Value>> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(run(installed.root.path()))
            })
            .join()
    })
    .map_err(|_| anyhow::anyhow!("pi_controller_failed"))??;
    installed.root.close()?;
    output["results"] = json!(results);
    output["executed"] = json!(true);
    output["cleanup"] = json!("confirmed");
    Ok(output)
}

const PROFILE: &str = r#"(version 1)
(allow default)
(deny network*)
(deny process-fork)
(deny file-write*)
(allow file-write* (subpath (param "WORK")) (literal "/dev/null"))
"#;

async fn run(root: &Path) -> Result<Vec<Value>> {
    let suite: Value =
        serde_json::from_str(include_str!("../../../contract/17-harness-cases.json"))?;
    // Validate the contract checksum and run the catalog-only switch once.
    let rehearsal = rehearse()?;
    let switch = rehearsal["results"]
        .as_array()
        .context("missing_results")?
        .iter()
        .find(|r| r["id"] == "switch-default")
        .context("missing_registry_case")?;
    let mut results = Vec::new();
    for case in suite["cases"].as_array().context("missing_cases")? {
        let id = case["id"].as_str().context("missing_case_name")?;
        if id == "switch-default" {
            results.push(json!({"id":id,"source":"registry","observed":switch["observed"]}));
            continue;
        }
        let work = tempfile::tempdir_in(root)?;
        let path = work.path().canonicalize()?;
        let sdk = root.join("sdk").canonicalize()?;
        std::fs::write(path.join("worker.mjs"), include_bytes!("worker.mjs"))?;
        // Poison files must never be discovered as project instructions.
        std::fs::write(path.join("AGENTS.md"), "unapproved-project-instructions")?;
        let mut child = Command::new("/usr/bin/sandbox-exec")
            .env_clear()
            .current_dir(&path)
            .env("HOME", &path)
            .env("TMPDIR", &path)
            .env("PI_CODING_AGENT_DIR", &path)
            .env("PI_OFFLINE", "1")
            .env("PI_SKIP_VERSION_CHECK", "1")
            .arg("-D")
            .arg(format!("WORK={}", path.display()))
            .args(["-p", PROFILE])
            .arg(root.join("node"))
            .arg("--permission")
            .arg(format!("--allow-fs-read={}", path.display()))
            .arg(format!("--allow-fs-read={}", sdk.display()))
            .arg(format!("--allow-fs-write={}", path.display()))
            .arg("--max-old-space-size=256")
            .arg(path.join("worker.mjs"))
            .arg(&sdk)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut gateway = ScriptedGateway::new("pi@1", id == "empty-catalog")?;
        let mut transport = Transport {
            input: child.stdin.take().context("missing_input")?,
            output: BufReader::new(
                child
                    .stdout
                    .take()
                    .context("missing_output")?
                    .take(256 * 1024),
            ),
        };
        let observed = timeout(
            Duration::from_secs(15),
            exercise(id, &mut transport, &mut gateway),
        )
        .await;
        drop(transport);
        let result = match observed {
            Ok(Ok(value)) => value,
            error => {
                let _ = child.kill().await;
                anyhow::bail!("pi_case_failed {id} {error:?}")
            }
        };
        if matches!(result.as_str(), "completed" | "pending") {
            let status = timeout(Duration::from_secs(3), child.wait()).await??;
            ensure!(status.success(), "unclean_pi_exit");
        } else {
            child.kill().await?;
            if result == "cancelled" {
                gateway.confirm_stopped()?;
            }
        }
        work.close()?;
        let mut observed = gateway.counters();
        observed["result"] = json!(result);
        if case["expect"].get("visibleTools").is_some() {
            let catalog = discover(&mut gateway)?;
            observed["visibleTools"] =
                json!(catalog.iter().map(|tool| &tool["name"]).collect::<Vec<_>>());
        }
        ensure!(
            observed == case["expect"],
            "unexpected_pi_observation {id} {observed}"
        );
        results.push(json!({"id":id,"source":"pi-sdk","observed":observed}));
    }
    Ok(results)
}

struct Transport {
    input: tokio::process::ChildStdin,
    output: BufReader<tokio::io::Take<tokio::process::ChildStdout>>,
}

impl Transport {
    async fn next(&mut self, kind: &str) -> Result<Value> {
        let mut bytes = Vec::new();
        (&mut self.output)
            .take(65537)
            .read_until(b'\n', &mut bytes)
            .await?;
        ensure!(
            bytes.len() <= 65536 && bytes.last() == Some(&b'\n'),
            "invalid_or_missing_frame {kind}"
        );
        let frame: Value = serde_json::from_slice(&bytes)?;
        ensure!(frame["kind"] == kind, "unexpected_pi_frame {kind}");
        Ok(frame)
    }
    async fn reply(&mut self, value: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&json!({"ok":true,"value":value}))?;
        ensure!(bytes.len() < 65536, "oversize_reply");
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        Ok(())
    }
}

fn discover(gateway: &mut ScriptedGateway) -> Result<Vec<Value>> {
    let bytes =
        gateway.list_tools(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#)?;
    let response: Value = serde_json::from_slice(&bytes)?;
    Ok(serde_json::from_value(response["result"]["tools"].clone())?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model: String,
    messages: Vec<Value>,
    stream: bool,
    stream_options: Value,
    store: bool,
    max_completion_tokens: u32,
    #[serde(default)]
    tools: Vec<Value>,
}

/// Extract aliases and schemas from the native serialized provider body.
/// Fail closed on hosted tools or unexpected provider options.
fn capture(body: &str) -> Result<Vec<u8>> {
    ensure!(
        body.len() <= 32768 && !body.contains("unapproved-project-instructions"),
        "pi_input_leak"
    );
    let request: Request = serde_json::from_str(body)?;
    ensure!(
        request.model == "code-review"
            && request.stream
            && !request.store
            && request.stream_options == json!({"include_usage":true})
            && request.max_completion_tokens == 256
            && (2..=8).contains(&request.messages.len())
            && request.messages[0]["role"] == "system"
            && request.messages[1]["role"] == "user",
        "pi_provider_options_changed"
    );
    let mut tools = Vec::new();
    for tool in request.tools {
        let name = &tool["function"]["name"];
        let parameters = &tool["function"]["parameters"];
        ensure!(
            name.is_string()
                && tool
                    == json!({"type":"function","function":{
            "name":name,"description":name,"parameters":parameters}}),
            "unexpected_provider_tool"
        );
        tools.push(json!({"name":name,"parameters":parameters}));
    }
    Ok(serde_jcs::to_vec(
        &json!({"model":request.model,"tools":tools}),
    )?)
}

fn stream(delta: Value, reason: &str, hold: bool) -> Value {
    let chunk = |delta: Value, stop: Value| {
        format!(
            "data: {}\n\n",
            json!({"id":"chatcmpl-trial",
        "object":"chat.completion.chunk","created":1,"model":"code-review",
        "choices":[{"index":0,"delta":delta,"finish_reason":stop}]})
        )
    };
    json!({"first":chunk(delta,Value::Null),"last":format!("{}data: [DONE]\n\n",chunk(json!({}),json!(reason))),"hold":hold})
}

async fn exercise(id: &str, io: &mut Transport, gateway: &mut ScriptedGateway) -> Result<String> {
    let ready = io.next("ready").await?;
    ensure!(
        ready["denied"] == true
            && ready["revision"] == "pi@1"
            && ready["node"].as_str().is_some_and(|s| s.starts_with("24.")),
        "unsupported_runtime"
    );
    let catalog = discover(gateway)?;
    let mut tools = catalog
        .iter()
        .map(|t| {
            json!({"name":format!("workspace_{}",t["name"].as_str().unwrap()),
        "parameters":t["inputSchema"]})
        })
        .collect::<Vec<_>>();
    let names = tools
        .iter()
        .map(|tool| tool["name"].clone())
        .collect::<Vec<_>>();
    if id == "missing-required-tool" {
        tools.pop();
    }
    if id == "wider-schema" {
        tools[1]["parameters"]["properties"]["path"]["enum"] =
            json!(["src/lib.rs", "tests/stock.rs"]);
    }
    io.reply(json!({"model":"code-review","tools":tools}))
        .await?;
    let discovery = io.next("discovery").await?;
    if id == "missing-required-tool" {
        ensure!(
            discovery["names"] == json!(&names[..2]),
            "missing_tool_undetected"
        );
        return Ok("unavailable".into());
    }
    ensure!(discovery["names"] == json!(names), "pi_discovery_changed");
    io.reply(Value::Null).await?;
    let sequence = [
        ("read_file", json!({"path":"src/lib.rs"})),
        (
            "propose_patch",
            json!({"path":"src/lib.rs","before":"2","after":"3"}),
        ),
        ("request_test", json!({"recipe":"rust-test@3"})),
    ];
    for turn in 0..=3 {
        let frame = io.next("model").await?;
        let bytes = capture(frame["body"].as_str().context("missing_pi_payload")?)?;
        if id == "wider-schema" || id == "revoke-between-turns" && turn == 1 {
            ensure!(gateway.model(&bytes).is_err(), "unauthorized_pi_request");
            ensure!(
                id == "wider-schema"
                    || gateway
                        .native_tool("request_test", sequence[2].1.clone())
                        .is_err(),
                "stale_tool"
            );
            return Ok("denied".into());
        }
        if id == "cancel-during-stream" {
            gateway.native_stream(&bytes)?;
            io.reply(stream(
                json!({"role":"assistant","content":"starting"}),
                "stop",
                true,
            ))
            .await?;
            io.next("stream_open").await?;
            gateway.cancel_stream()?;
            ensure!(
                gateway
                    .native_tool("propose_patch", sequence[1].1.clone())
                    .is_err(),
                "late_tool"
            );
            return Ok("cancelled".into());
        }
        gateway.model(&bytes)?;
        if turn == 3 || matches!(id, "empty-catalog" | "unapproved-server-tool") {
            let result = if turn == 3 { "pending" } else { "completed" };
            io.reply(stream(
                json!({"role":"assistant","content":result}),
                "stop",
                false,
            ))
            .await?;
            let done = io.next("done").await?;
            ensure!(
                done["content"] == json!([{"type":"text","text":result}]),
                "unexpected_pi_output"
            );
            io.reply(Value::Null).await?;
            return Ok(result.into());
        }
        let (name, args) = &sequence[turn];
        let alias = format!("workspace_{name}");
        let call = format!("call_{turn}");
        let delta = json!({"role":"assistant","tool_calls":[{"index":0,"id":call,"type":"function",
            "function":{"name":alias,"arguments":serde_json::to_string(args)?}}]});
        io.reply(stream(delta, "tool_calls", false)).await?;
        let actual = io.next("tool").await?;
        ensure!(
            actual == json!({"kind":"tool","name":alias,"id":call,"args":args}),
            "unexpected_pi_call"
        );
        let value = gateway.native_tool(name, args.clone())?;
        if id == "revoke-between-turns" {
            gateway.revoke();
        }
        io.reply(json!(value)).await?;
    }
    anyhow::bail!("too_many_pi_turns")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn body() -> Value {
        json!({"model":"code-review","messages":[{"role":"system"},{"role":"user"}],
            "stream":true,"stream_options":{"include_usage":true},"store":false,
            "max_completion_tokens":256})
    }

    #[test]
    fn transport_rejects_project_context_and_hosted_tools() -> Result<()> {
        let mut gateway = ScriptedGateway::new("pi@1", true)?;
        let mut request = body();
        gateway.model(&capture(&request.to_string())?)?;
        request["messages"][1]["content"] = json!("unapproved-project-instructions");
        assert!(capture(&request.to_string()).is_err());
        request = body();
        request["tools"] = json!([{"type":"web_search"}]);
        assert!(capture(&request.to_string()).is_err());
        request["tools"] = json!([{"type":"function","function":{
            "name":"load_skill","description":"load_skill","parameters":{}}}]);
        assert!(gateway.model(&capture(&request.to_string())?).is_err());
        request = body();
        request["functions"] = json!([]);
        assert!(capture(&request.to_string()).is_err());
        assert!(capture(&" ".repeat(32769)).is_err());
        assert_eq!(gateway.model_calls(), 1);
        Ok(())
    }

    #[test]
    fn inventory_never_executes_and_pins_transitive_dependencies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let sdk = root.path().join("sdk");
        let node = root.path().join("node");
        std::fs::create_dir_all(sdk.join("node_modules/library"))?;
        std::fs::write(&node, "inert")?;
        std::fs::write(
            sdk.join("package.json"),
            r#"{"name":"@earendil-works/pi-coding-agent","version":"1.12.0"}"#,
        )?;
        let dependency = sdk.join("node_modules/library/module.js");
        std::fs::write(&dependency, "old")?;
        let pins = trial(&node, &sdk, None, None)?;
        assert_eq!(pins["executed"], false);
        assert!(trial(&node, &sdk, pins["nodeSha256"].as_str(), None).is_err());
        std::fs::write(&dependency, "changed")?;
        assert!(
            trial(
                &node,
                &sdk,
                pins["nodeSha256"].as_str(),
                pins["sdkSha256"].as_str()
            )
            .is_err()
        );
        symlink(&node, sdk.join("unapproved"))?;
        assert!(trial(&node, &sdk, None, None).is_err());
        Ok(())
    }
}
