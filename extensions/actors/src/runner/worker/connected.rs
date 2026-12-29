//! A fresh native SDK drives each turn. The model route reconstructs history
//! independently. Only the captured model/tool surface crosses the network,
//! never SDK state, local paths, model destinations or credentials.
use super::*;
use crate::{
    environment::digest,
    harness::{
        Catalog, pi, rig,
        worker::{Driver, Worker},
    },
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

const FRAME_LIMIT: usize = 65536;
const MAX_TURNS: usize = 8;

struct Pipe<R, W> {
    frames: R,
    input: W,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Pipe<R, W> {
    async fn next(&mut self, kind: &str) -> Result<Value> {
        let mut bytes = Vec::new();
        (&mut self.frames)
            .take(FRAME_LIMIT as u64)
            .read_until(b'\n', &mut bytes)
            .await?;
        ensure!(bytes.last() == Some(&b'\n'), "incomplete SDK frame");
        let frame = api::parse_object(&bytes)?;
        ensure!(frame["kind"] == kind, "unexpected SDK frame");
        Ok(frame)
    }

    async fn reply(&mut self, value: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&json!({"ok":true,"value":value}))?;
        ensure!(bytes.len() < FRAME_LIMIT, "SDK reply limit");
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        Ok(())
    }
}

struct Session<'a, G> {
    gateway: &'a G,
    plan: Value,
    sequence: u64,
    pending: bool,
}

impl<G: Gateway> Session<'_, G> {
    async fn send(&mut self, mut request: Value) -> Result<Value> {
        ensure!(!self.pending, "previous outcome uncertain");
        request["sequence"] = json!(self.sequence);
        request["run"] = self.plan["run"].clone();
        request["generation"] = self.plan["generation"].clone();
        let body = json!({"attempt":self.plan["attempt"],"worker":request});
        self.pending = true;
        let (status, reply) = self.gateway.submit(&body).await?;
        ensure!(status == 200, "attempt stopped or request denied");
        self.pending = false;
        self.sequence += 1;
        Ok(reply)
    }

    async fn event(&mut self, event: Value) -> Result<()> {
        ensure!(
            self.send(event).await? == json!({"accepted":true}),
            "event not accepted"
        );
        Ok(())
    }

    async fn mcp(&mut self, method: &str, params: Value) -> Result<Value> {
        let request = json!({"jsonrpc":"2.0","id":self.sequence,"method":method,"params":params});
        let reply = self.send(json!({"kind":"mcp","request":request})).await?;
        ensure!(
            reply == json!({"response":reply["response"]}),
            "unexpected MCP reply"
        );
        Ok(reply["response"].clone())
    }

    async fn execute<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
        &mut self,
        pipe: &mut Pipe<R, W>,
        driver: Driver,
    ) -> Result<String> {
        let catalog = verify_plan(&self.plan)?;
        let adapter = Worker::project(driver, &catalog)?;
        let expected = catalog.discovery(self.sequence);
        ensure!(
            self.mcp("tools/list", json!({})).await? == expected,
            "unapproved MCP discovery"
        );
        let mut native = api::parse_object(&adapter.model_payload()?)?;
        native["input"] = self.plan["input"].clone();
        pipe.reply(native).await?;
        let names = catalog
            .tools
            .iter()
            .map(|t| driver.alias(t))
            .collect::<Vec<_>>();
        ensure!(
            pipe.next("discovery").await? == json!({"kind":"discovery","names":names}),
            "SDK discovery changed"
        );
        self.event(json!({"kind":"progress","stage":"started"}))
            .await?;
        pipe.reply(Value::Null).await?;
        for turn in 0..MAX_TURNS {
            let frame = pipe.next("model").await?;
            let raw = frame["body"].as_str().context("missing SDK request")?;
            ensure!(
                frame == json!({"kind":"model","body":raw}),
                "unexpected model fields"
            );
            api::parse_object(raw.as_bytes())?;
            let bytes = match driver {
                Driver::GooseManaged => serde_jcs::to_vec(&api::parse_object(raw.as_bytes())?)?,
                Driver::Rig => rig::capture(raw, turn)?,
                Driver::Pi => pi::capture(raw)?,
                _ => bail!("unsupported worker"),
            };
            adapter.inspect(&bytes)?;
            let reply = self
                .send(json!({"kind":"model","surface":api::parse_object(&bytes)?}))
                .await?;
            if let Some(output) = reply["reply"]["output"].as_str() {
                ensure!(
                    (1..=4096).contains(&output.len())
                        && reply == json!({"reply":{"output":output}}),
                    "invalid final output"
                );
                pipe.reply(stream(json!({"role":"assistant","content":output}), "stop"))
                    .await?;
                ensure!(
                    pipe.next("done").await?
                        == json!({"kind":"done","content":[{"type":"text","text":output}]}),
                    "inconsistent SDK result"
                );
                pipe.reply(Value::Null).await?;
                return Ok(output.to_owned());
            }
            let alias = reply["reply"]["tool"]["name"]
                .as_str()
                .context("missing model tool")?;
            let args = &reply["reply"]["tool"]["arguments"];
            let tool = catalog
                .tools
                .iter()
                .find(|t| driver.alias(t) == alias)
                .context("unapproved alias")?;
            ensure!(
                reply == json!({"reply":{"tool":{"name":alias,"arguments":args}}})
                    && turn + 1 < MAX_TURNS,
                "invalid or excessive tool request"
            );
            tool.validate(args)?;
            let call = format!("call_{turn}");
            pipe.reply(stream(
                json!({"role":"assistant","tool_calls":[{"index":0,"id":call,"type":"function",
                "function":{"name":alias,"arguments":serde_json::to_string(args)?}}]}),
                "tool_calls",
            ))
            .await?;
            ensure!(
                pipe.next("tool").await?
                    == json!({"kind":"tool","name":alias,"id":call,"args":args}),
                "unapproved SDK tool call"
            );
            let id = self.sequence;
            let response = self
                .mcp("tools/call", json!({"name":tool.name,"arguments":args}))
                .await?;
            let text = response["result"]["content"][0]["text"]
                .as_str()
                .context("missing tool result")?;
            ensure!(
                text.len() <= 4096
                    && response
                        == json!({"jsonrpc":"2.0","id":id,"result":{"resultType":"complete","content":[{"type":"text","text":text}]}}),
                "unexpected tool result"
            );
            pipe.reply(json!(text)).await?;
        }
        bail!("model turn limit")
    }
}

fn sha256(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .is_some_and(|h| {
            h.len() == 64
                && h.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

fn verify_plan(plan: &Value) -> Result<Catalog> {
    let catalog: Catalog = serde_json::from_value(plan["catalog"].clone())?;
    ensure!(
        plan.as_object().is_some_and(|p| p.len() == 9)
            && plan["input"]
                .as_str()
                .is_some_and(|s| (1..=4096).contains(&s.len()))
            && sha256(&plan["snapshotDigest"])
            && sha256(&json!(catalog.scope))
            && catalog.revision == 19
            && catalog.model == "code-review"
            && plan["catalogDigest"] == digest(&catalog)?
            && plan["generation"] == catalog.generation
            && plan["run"] == catalog.run
            && plan["attempt"] == catalog.attempt
            && plan["deadline"] == catalog.expires_at,
        "invalid review plan"
    );
    catalog.verify_schemas()?;
    Ok(catalog)
}

// Adapt a single admitted gateway decision to the SDK's private streaming
// transport. Never fabricate provider usage or accept a partial completion.
fn stream(delta: Value, reason: &str) -> Value {
    let chunk = |delta: Value, stop: Value| {
        format!(
            "data: {}\n\n",
            json!({"id":"chatcmpl-worker",
        "object":"chat.completion.chunk","created":1,"model":"code-review",
        "choices":[{"index":0,"delta":delta,"finish_reason":stop}]})
        )
    };
    json!({"first":chunk(delta,Value::Null),"last":format!("{}data: [DONE]\n\n",chunk(json!({}),json!(reason)))})
}

async fn drive(
    gateway: &impl Gateway,
    attempt: &str,
    deadline: i64,
    harness: &str,
    output: impl AsyncRead + Unpin,
    input: impl AsyncWrite + Unpin,
) -> Result<()> {
    let driver = Driver::resolve(harness)?;
    let mut pipe = Pipe {
        frames: BufReader::new(output.take(512 * 1024)),
        input,
    };
    let frame = pipe.next("ready").await?;
    ensure!(
        frame["revision"] == harness
            && frame["denied"] == true
            && match driver {
                Driver::GooseManaged => frame["sdk"] == "0.1.0-alpha.17",
                Driver::Rig => frame["sdk"] == "0.47.2",
                Driver::Pi => frame["node"].as_str().is_some_and(|s| s.starts_with("24.")),
                _ => false,
            },
        "missing SDK isolation or unsupported revision"
    );
    let plan = download(gateway, attempt, deadline, harness).await?;
    let mut session = Session {
        gateway,
        plan,
        sequence: 1,
        pending: false,
    };
    match session.execute(&mut pipe, driver).await {
        Ok(output) => {
            session
                .event(json!({"kind":"result","output":output}))
                .await
        }
        Err(err) => {
            // A denied, ambiguous, or cancelled request ends the channel.
            // Never replace an uncertain sequence with a different frame.
            if !session.pending {
                let _ = session
                    .event(json!({"kind":"result","failure":"failed"}))
                    .await;
            }
            Err(err)
        }
    }
}

pub(super) async fn run(
    gateway: &impl Gateway,
    attempt: &str,
    deadline: i64,
    harness: &str,
) -> Result<()> {
    ensure!(
        cfg!(target_os = "linux"),
        "SDK Jobs require a Linux sandbox"
    );
    let work = tempfile::Builder::new()
        .prefix("sdk-")
        .tempdir_in("/workspace")?;
    if harness == "pi@1" {
        fs::write(
            work.path().join("worker.mjs"),
            include_bytes!("../../harness/pi/worker.mjs"),
        )
        .await?;
    }
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .args(["worker-sdk", harness])
        .env_clear()
        .current_dir(work.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let outcome = drive(
        gateway,
        attempt,
        deadline,
        harness,
        child.stdout.take().context("missing SDK output")?,
        child.stdin.take().context("missing SDK input")?,
    )
    .await;
    if outcome.is_err() {
        let _ = child.kill().await;
    }
    let status = child.wait().await?;
    work.close()?;
    outcome?;
    ensure!(status.success(), "SDK exit failed");
    Ok(())
}

#[cfg(test)]
mod tests;
