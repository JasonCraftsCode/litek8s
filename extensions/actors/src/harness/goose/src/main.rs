//! Goose 1.64.0 agent loop, with exactly one coordinator-backed ToolProvider.
//! No CLI profile, skill directories, local commands or provider credentials.
use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use oi_kit_agent::{
    machine::{MachineSession, StateMachine, Step},
    operation::{
        ConversationEffect, Emitter, Inference, InferenceInput, Operation, OperationResult,
        RunStatus, applied, yielded_with,
    },
    tool::{ToolOperation, ToolProvider},
};
use oi_kit_provider_types::conversation::{Conversation, message::Message};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, ErrorData, Tool};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    net::TcpListener,
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

fn ask(frame: Value) -> Result<Value> {
    let bytes = serde_json::to_vec(&frame)?;
    ensure!(bytes.len() < 65536, "oversize worker frame");
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    out.flush()?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(65537)
        .read_until(b'\n', &mut bytes)?;
    ensure!(
        bytes.len() <= 65536 && bytes.last() == Some(&b'\n'),
        "controller closed"
    );
    let reply: Value = serde_json::from_slice(&bytes)?;
    ensure!(reply["ok"] == true, "controller denied");
    Ok(reply["value"].clone())
}

struct Session(Conversation);
impl MachineSession for Session {
    fn id(&self) -> &str {
        "review"
    }
    fn conversation(&self) -> Option<&Conversation> {
        Some(&self.0)
    }
}

struct Workspace(Vec<Tool>);

#[async_trait]
impl ToolProvider<Session> for Workspace {
    async fn tools(&self, _: &Session) -> Result<Vec<Tool>> {
        Ok(self.0.clone())
    }

    async fn call(
        &self,
        _: &Session,
        id: &str,
        call: CallToolRequestParams,
        _: &Emitter,
    ) -> Result<CallToolResult, ErrorData> {
        let text = ask(json!({"kind":"tool","id":id,"name":call.name,"args":call.arguments}))
            .ok()
            .and_then(|v| v.as_str().filter(|s| s.len() <= 4096).map(String::from))
            .context("tool denied")
            .map_err(|_| ErrorData::internal_error("tool denied", None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }
}

struct Model;
impl Operation<Session> for Model {
    fn name(&self) -> &'static str {
        "mediated-model"
    }
}

fn decision(reply: &Value, tools: &[Tool]) -> Result<OperationResult<ConversationEffect>> {
    let first = reply["first"]
        .as_str()
        .and_then(|s| s.strip_prefix("data: "))
        .context("no frame")?;
    ensure!(
        reply["last"]
            .as_str()
            .is_some_and(|s| s.ends_with("data: [DONE]\n\n")),
        "unfinished stream"
    );
    let chunk: Value = serde_json::from_str(first)?;
    let delta = &chunk["choices"][0]["delta"];
    if let Some(calls) = delta.get("tool_calls") {
        let calls = calls.as_array().context("invalid calls")?;
        ensure!(
            calls.len() == 1 && delta.get("content").is_none(),
            "invalid tool batch"
        );
        let f = &calls[0]["function"];
        let name = f["name"].as_str().context("missing tool")?;
        ensure!(tools.iter().any(|t| t.name == name), "unknown tool");
        let params = CallToolRequestParams::new(name.to_owned()).with_arguments(
            serde_json::from_str(f["arguments"].as_str().context("missing arguments")?)?,
        );
        let message = Message::assistant()
            .with_tool_request(calls[0]["id"].as_str().context("missing id")?, Ok(params));
        applied([message.into()])
    } else {
        let output = delta["content"].as_str().context("missing output")?;
        yielded_with([Message::assistant().with_text(output).into()])
    }
}

#[async_trait]
impl Inference<Session> for Model {
    fn applies(&self, _: &Conversation) -> bool {
        true
    }
    async fn infer(
        &self,
        _: &Session,
        _: &Conversation,
        input: InferenceInput,
        _: &Emitter,
    ) -> Result<OperationResult<ConversationEffect>> {
        ensure!(
            input.prompt_parts.is_empty() && input.moim_parts.is_empty(),
            "unexpected context"
        );
        // Capture the tools from Goose's assembled inference input on every turn.
        // Only the coordinator supplies model history, including skill results.
        let tools: Vec<_> = input
            .tools
            .iter()
            .map(|t| json!({"name":t.name,"parameters":t.input_schema.as_ref()}))
            .collect();
        let body = json!({"model":"code-review","tools":tools});
        let reply = ask(json!({"kind":"model","body":serde_json::to_string(&body)?}))?;
        decision(&reply, &input.tools)
    }
}

fn workspace(plan: &Value) -> Result<Workspace> {
    ensure!(plan["model"] == "code-review", "unsupported model");
    let mut tools = Vec::new();
    for entry in plan["tools"].as_array().context("missing tools")? {
        let name = entry["name"].as_str().context("missing name")?;
        ensure!(
            matches!(
                name,
                "read_file" | "propose_patch" | "request_test" | "load_skill"
            ),
            "unknown tool"
        );
        tools.push(Tool::new_with_raw(
            name.to_owned(),
            None,
            Arc::new(serde_json::from_value(entry["parameters"].clone())?),
        ));
    }
    Ok(Workspace(tools))
}

fn main() -> Result<()> {
    // Tokio's I/O driver opens sockets at startup. Only synchronous private
    // stdio is needed in this worker, including during inference.
    tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(run())
}

async fn run() -> Result<()> {
    let denied = TcpListener::bind(("127.0.0.1", 0))
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
    ensure!(denied, "missing network isolation");
    let plan = ask(
        json!({"kind":"ready","denied":true,"revision":"goose-managed@1","sdk":"0.1.0-alpha.17"}),
    )?;
    let mut session = Session(Conversation::new_unvalidated([
        Message::user().with_text(plan["input"].as_str().context("missing input")?)
    ]));
    let cancel = CancellationToken::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let emit = Emitter::new(tx, cancel.clone());
    let operation = ToolOperation::new().with_provider(Arc::new(workspace(&plan)?));
    let machine = StateMachine::new(
        vec![
            Step::Operation(Arc::new(operation)),
            Step::Inference(Arc::new(Model)),
        ],
        cancel,
    );
    let discovered = machine
        .collect_inference_input(&session, &session.0)
        .await?;
    let names: Vec<_> = discovered.tools.iter().map(|t| t.name.as_ref()).collect();
    ask(json!({"kind":"discovery","names":names}))?;
    for _ in 0..16 {
        let mut step = machine.step(&session, &emit).await?;
        ensure!(step.effects.len() == 1, "invalid step");
        let Some(ConversationEffect::AppendMessage(message)) = step.effects.pop() else {
            bail!("invalid effect")
        };
        match step.status {
            RunStatus::Yielded => {
                let output = message
                    .content
                    .first()
                    .and_then(|c| c.as_text())
                    .context("no output")?;
                ask(json!({"kind":"done","content":[{"type":"text","text":output}]}))?;
                return Ok(());
            }
            RunStatus::Continuing => session.0.push(message),
            RunStatus::Cancelled => bail!("cancelled"),
        }
    }
    bail!("turn limit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn goose_only_discovers_supplied_operations() -> Result<()> {
        let skill = json!({"name":"load_skill","parameters":{"type":"object","required":["name"],
            "additionalProperties":false,"properties":{"name":{"type":"string","enum":["stock-check"]}}}});
        let session = Session(Conversation::new_unvalidated([
            Message::user().with_text("Review")
        ]));
        for tools in [json!([]), json!([skill])] {
            let plan = json!({"model":"code-review","tools":tools});
            let provider = workspace(&plan)?;
            let operation = ToolOperation::new().with_provider(Arc::new(provider));
            let machine = StateMachine::new(
                vec![
                    Step::Operation(Arc::new(operation)),
                    Step::Inference(Arc::new(Model)),
                ],
                CancellationToken::new(),
            );
            let input = machine
                .collect_inference_input(&session, &session.0)
                .await?;
            assert!(input.prompt_parts.is_empty());
            let actual: Vec<_> = input
                .tools
                .iter()
                .map(|t| json!({"name":t.name,"parameters":t.input_schema.as_ref()}))
                .collect();
            assert_eq!(json!(actual), tools);
        }
        assert!(
            workspace(&json!({"model":"code-review","tools":[{"name":"shell","parameters":{}}]}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn no_implicit_skill_or_partial_completion() -> Result<()> {
        let delta = json!({"tool_calls":[{"id":"call_0","function":{"name":"load_skill","arguments":"{\"name\":\"stock-check\"}"}}]});
        let chunk = json!({"choices":[{"delta":delta}]});
        let mut reply = json!({"first":format!("data: {chunk}\n\n"),"last":"data: [DONE]\n\n"});
        assert!(decision(&reply, &[]).is_err());
        let tools = vec![Tool::new("load_skill", "", Arc::new(Default::default()))];
        assert!(decision(&reply, &tools).is_ok());
        reply["last"] = json!("");
        assert!(decision(&reply, &tools).is_err());
        Ok(())
    }
}
