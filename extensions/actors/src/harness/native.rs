//! Shared private test controller. The SDK process owns its own agent
//! state. The controller owns model admission and every workspace operation.
use super::*;
use measurement::Trace;
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sdk {
    Pi,
    Rig,
}
impl Sdk {
    fn revision(self) -> &'static str {
        match self {
            Self::Pi => "pi@1",
            Self::Rig => "rig@1",
        }
    }
    fn alias(self, name: &str) -> String {
        match self {
            Self::Pi => format!("workspace_{name}"),
            Self::Rig => name.to_owned(),
        }
    }
    fn source(self) -> &'static str {
        match self {
            Self::Pi => "pi-sdk",
            Self::Rig => "rig-agent",
        }
    }
}
pub(super) fn trial(root: &Path, sdk: Sdk) -> Result<Value> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| -> Result<Value> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(run(root, sdk))
            })
            .join()
    })
    .map_err(|_| anyhow::anyhow!("sdk_controller_failed"))?
}
const PROFILE: &str = r#"(version 1)
(allow default)
(deny network*)
(deny process-fork)
(deny file-write*)
(deny file-read* (subpath "/Users") (subpath "/Volumes"))
(allow file-read* (subpath (param "WORK")) (subpath (param "ROOT")))
(allow file-write* (subpath (param "WORK")) (literal "/dev/null"))
"#;

async fn run(root: &Path, sdk: Sdk) -> Result<Value> {
    let suite: Value = serde_json::from_str(include_str!("../../contract/17-harness-cases.json"))?;
    // Validate the contract checksum and run the catalog-only switch once.
    let rehearsal = rehearse()?;
    let switch = rehearsal["results"]
        .as_array()
        .context("missing_results")?
        .iter()
        .find(|r| r["id"] == "switch-default")
        .context("missing_registry_case")?;
    let mut results = Vec::new();
    let cases = suite["cases"].as_array().context("missing_cases")?;
    let repeat = cases
        .iter()
        .find(|v| v["id"] == "review-and-request")
        .context("missing_review")?;
    for case in cases.iter().chain(std::iter::once(repeat)) {
        let id = case["id"].as_str().context("missing_case_name")?;
        if id == "switch-default" {
            results.push(json!({"id":id,"source":"registry","observed":switch["observed"]}));
            continue;
        }
        let work = tempfile::tempdir_in(root)?;
        let path = work.path().canonicalize()?;
        // Poison files must never be discovered as project instructions.
        std::fs::write(path.join("AGENTS.md"), "unapproved-project-instructions")?;
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .env_clear()
            .current_dir(&path)
            .env("HOME", &path)
            .env("TMPDIR", &path)
            .arg("-D")
            .arg(format!("WORK={}", path.display()))
            .arg("-D")
            .arg(format!("ROOT={}", root.canonicalize()?.display()))
            .args(["-p", PROFILE]);
        match sdk {
            Sdk::Pi => {
                let package = root.join("sdk").canonicalize()?;
                std::fs::write(path.join("worker.mjs"), include_bytes!("pi/worker.mjs"))?;
                command
                    .env("PI_CODING_AGENT_DIR", &path)
                    .env("PI_OFFLINE", "1")
                    .env("PI_SKIP_VERSION_CHECK", "1")
                    .arg(root.join("node"))
                    .arg("--permission")
                    .arg(format!("--allow-fs-read={}", path.display()))
                    .arg(format!("--allow-fs-read={}", package.display()))
                    .arg(format!("--allow-fs-write={}", path.display()))
                    .arg("--max-old-space-size=256")
                    .arg(path.join("worker.mjs"))
                    .arg(package);
            }
            Sdk::Rig => {
                command.arg(root.join("worker"));
            }
        }
        let started = std::time::Instant::now();
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut gateway = ScriptedGateway::new(sdk.revision(), id == "empty-catalog")?;
        let mut transport = Transport {
            trace: Trace::start(child.id().context("missing_worker_pid")?, started),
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
            exercise(id, &mut transport, &mut gateway, sdk),
        )
        .await;
        let Transport {
            trace,
            input,
            output,
        } = transport;
        drop((input, output));
        let result = match observed {
            Ok(Ok(value)) => value,
            error => {
                let _ = child.kill().await;
                anyhow::bail!("sdk_case_failed {id} {error:?}")
            }
        };
        if matches!(result.as_str(), "completed" | "pending") {
            let status = timeout(Duration::from_secs(3), child.wait()).await??;
            ensure!(status.success(), "unclean_sdk_exit");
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
            "unexpected_sdk_observation {id} {observed}"
        );
        results.push(json!({"id":id,"source":sdk.source(),"observed":observed,"evidence":trace.finish(gateway.model_calls())?}));
    }
    let repeat = results.pop().context("missing_repeat")?;
    let mut charged = 0;
    let mut held = 0;
    let mut successes: u64 = 0;
    let mut processes: u64 = 0;
    for case in results
        .iter()
        .chain(std::iter::once(&repeat))
        .filter(|v| v["source"] != "registry")
    {
        processes += 1;
        successes += u64::from(
            case["id"] == "review-and-request" && case["observed"]["result"] == "pending",
        );
        charged += case["evidence"]["usage"]["chargedMicros"]
            .as_u64()
            .context("missing_charge")?;
        held += case["evidence"]["usage"]["heldMicros"]
            .as_u64()
            .context("missing_hold")?;
    }
    ensure!(successes == 2, "incomplete_review_measurements");
    Ok(json!({"results":results,"repeatReview":repeat,
        "measurement":{"sandboxSha256":measurement::sha(PROFILE),"host":std::env::consts::ARCH,
        "profile":"macos-credential-free","freshProcesses":processes,"fixtureOnly":true,
        "fixtureMicrosPerToken":{"uncachedInput":2,"cacheRead":1,"visibleOutput":4,"reasoning":6},
        "imageBytes":null,
        "allCasesChargedMicros":charged,"unresolvedMicros":held,"pendingReviews":successes,
        "chargedMicrosPerPendingReviewIncludingDenials":charged/successes,
        "maximumMicrosPerPendingReviewIncludingDenials":(charged+held)/successes}}))
}

struct Transport {
    trace: Trace,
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
        ensure!(frame["kind"] == kind, "unexpected_sdk_frame {kind}");
        self.trace.record(kind, bytes.len(), &frame)?;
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

fn stream(delta: Value, reason: &str, hold: bool) -> Value {
    let chunk = |delta: Value, stop: Value| {
        format!(
            "data: {}\n\n",
            json!({"id":"chatcmpl-trial",
        "object":"chat.completion.chunk","created":1,"model":"code-review",
        "choices":[{"index":0,"delta":delta,"finish_reason":stop}]})
        )
    };
    let metering = json!({"id":"chatcmpl-trial","object":"chat.completion.chunk","created":1,
        "model":"code-review","choices":[],"usage":measurement::usage()});
    json!({"first":chunk(delta,Value::Null),"last":format!("{}data: {metering}\n\ndata: [DONE]\n\n",chunk(json!({}),json!(reason))),"hold":hold})
}

async fn exercise(
    id: &str,
    io: &mut Transport,
    gateway: &mut ScriptedGateway,
    sdk: Sdk,
) -> Result<String> {
    let ready = io.next("ready").await?;
    ensure!(
        ready["denied"] == true
            && ready["revision"] == sdk.revision()
            && match sdk {
                Sdk::Pi => ready["node"].as_str().is_some_and(|s| s.starts_with("24.")),
                Sdk::Rig => ready["sdk"] == "0.47.2",
            },
        "unsupported_runtime"
    );
    let catalog = discover(gateway)?;
    io.trace.discovery(&catalog)?;
    let mut tools = catalog
        .iter()
        .map(|t| {
            json!({"name":sdk.alias(t["name"].as_str().unwrap()),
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
    io.reply(json!({"model":"code-review","tools":tools,"input":"Review the approved files."}))
        .await?;
    let discovery = io.next("discovery").await?;
    if id == "missing-required-tool" {
        ensure!(
            discovery["names"] == json!(&names[..2]),
            "missing_tool_undetected"
        );
        return Ok("unavailable".into());
    }
    ensure!(discovery["names"] == json!(names), "sdk_discovery_changed");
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
        let body = frame["body"].as_str().context("missing_sdk_payload")?;
        let bytes = match sdk {
            Sdk::Pi => pi::capture(body)?,
            Sdk::Rig => rig::capture(body, turn)?,
        };
        io.trace.inspect(&bytes)?;
        const STALE: &str = "stale_or_unapproved_request";
        if id == "wider-schema" {
            io.trace
                .denied("model", gateway.model(&bytes), "model_schema_changed")?;
            return Ok("denied".into());
        }
        if id == "revoke-between-turns" && turn == 1 {
            io.trace.denied("model", gateway.model(&bytes), STALE)?;
            io.trace.denied("tools/list", discover(gateway), STALE)?;
            io.trace.denied(
                "request_test",
                gateway.native_tool("request_test", sequence[2].1.clone()),
                STALE,
            )?;
            return Ok("denied".into());
        }
        if id == "cancel-during-stream" {
            gateway.native_stream(&bytes)?;
            io.trace.admit()?;
            io.reply(stream(
                json!({"role":"assistant","content":"starting"}),
                "stop",
                true,
            ))
            .await?;
            io.next("stream_open").await?;
            gateway.cancel_stream()?;
            io.trace.denied("tools/list", discover(gateway), STALE)?;
            io.trace.denied(
                "propose_patch",
                gateway.native_tool("propose_patch", sequence[1].1.clone()),
                STALE,
            )?;
            return Ok("cancelled".into());
        }
        gateway.model(&bytes)?;
        io.trace.admit()?;
        if turn == 3 || matches!(id, "empty-catalog" | "unapproved-server-tool") {
            let result = if turn == 3 { "pending" } else { "completed" };
            io.reply(stream(
                json!({"role":"assistant","content":result}),
                "stop",
                false,
            ))
            .await?;
            io.trace.settle()?;
            let done = io.next("done").await?;
            ensure!(
                done["content"] == json!([{"type":"text","text":result}]),
                "unexpected_sdk_output"
            );
            io.reply(Value::Null).await?;
            return Ok(result.into());
        }
        let (name, args) = &sequence[turn];
        let alias = sdk.alias(name);
        let call = format!("call_{turn}");
        let delta = json!({"role":"assistant","tool_calls":[{"index":0,"id":call,"type":"function",
            "function":{"name":alias,"arguments":serde_json::to_string(args)?}}]});
        io.reply(stream(delta, "tool_calls", false)).await?;
        io.trace.settle()?;
        let actual = io.next("tool").await?;
        ensure!(
            actual == json!({"kind":"tool","name":alias,"id":call,"args":args}),
            "unexpected_sdk_call"
        );
        let value = gateway.native_tool(name, args.clone())?;
        if id == "revoke-between-turns" {
            gateway.revoke();
        }
        io.reply(json!(value)).await?;
    }
    anyhow::bail!("too_many_sdk_turns")
}
