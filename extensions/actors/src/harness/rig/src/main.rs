//! Opt-in Rig worker. All private I/O goes through the bounded controller
//! protocol. No HTTP client, environment provider or local tool is registered.
use anyhow::{Context, Result, ensure};
use rig_agent::run::{AgentRun, AgentRunStep, ModelTurn, PendingToolCall, TurnPolicy};
use rig_core::{
    completion::{ToolDefinition, Usage},
    message::{AssistantContent, AssistantMessage, ToolCall, ToolFunction, ToolName},
    tool::{ToolOutput, ToolResult},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{self, BufRead, Read, Write},
    net::TcpListener,
    sync::Arc,
};

fn ask(frame: Value) -> Result<Value> {
    let bytes = serde_json::to_vec(&frame)?;
    ensure!(bytes.len() < 65536, "oversize_worker_frame");
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    out.flush()?;
    let mut response = Vec::new();
    io::stdin()
        .lock()
        .take(65537)
        .read_until(b'\n', &mut response)?;
    ensure!(
        response.len() <= 65536 && response.last() == Some(&b'\n'),
        "controller_closed"
    );
    let reply: Value = serde_json::from_slice(&response)?;
    ensure!(reply["ok"] == true, "controller_denied");
    Ok(reply["value"].clone())
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().context("missing_string")
}

fn model_turn(response: Value, names: &BTreeSet<String>) -> Result<ModelTurn> {
    let first = text(&response, "first")?
        .strip_prefix("data: ")
        .context("missing_frame")?;
    let chunk: Value = serde_json::from_str(first)?;
    let delta = &chunk["choices"][0]["delta"];
    let content = if let Some(calls) = delta["tool_calls"].as_array() {
        ensure!(calls.len() == 1, "unexpected_tool_batch");
        let call = &calls[0];
        let f = &call["function"];
        let name = text(f, "name")?;
        ensure!(names.contains(name), "unregistered_tool");
        let args: Value = serde_json::from_str(text(f, "arguments")?)?;
        ensure!(args.is_object(), "invalid_arguments");
        AssistantContent::ToolCall(ToolCall::from_wire(
            text(call, "id")?,
            ToolFunction::new(ToolName::new(name)?, args),
        ))
    } else {
        AssistantContent::text(text(delta, "content")?)
    };
    ensure!(
        text(&response, "last")?.ends_with("data: [DONE]\n\n"),
        "unfinished_stream"
    );
    Ok(ModelTurn::new(
        AssistantMessage::default(),
        vec![content],
        Usage::default(),
        TurnPolicy::new(names.clone(), None, None)?,
        chunk,
    ))
}

fn main() -> Result<()> {
    // No external destination is contacted. A listener that succeeds marks
    // the sandbox unavailable before even fetching the synthetic catalog.
    let denied = TcpListener::bind(("127.0.0.1", 0))
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
    ensure!(denied, "missing_network_isolation");
    let plan = ask(json!({"kind":"ready","denied":denied,"revision":"rig@1","sdk":"0.47.2"}))?;
    ensure!(plan["model"] == "code-review", "unapproved_route");
    let mut definitions = Vec::new();
    let mut names = BTreeSet::new();
    for tool in plan["tools"].as_array().context("missing_tools")? {
        let name = text(tool, "name")?;
        ensure!(
            matches!(name, "read_file" | "propose_patch" | "request_test")
                && names.insert(name.to_owned()),
            "unknown_or_duplicate_tool"
        );
        definitions.push(Arc::new(ToolDefinition::new(
            ToolName::new(name)?,
            name,
            tool["parameters"].clone(),
        )));
    }
    ask(
        json!({"kind":"discovery","names":definitions.iter().map(|t|t.name.as_str()).collect::<Vec<_>>()}),
    )?;
    let task = text(&plan, "input")?;
    ensure!(!task.is_empty() && task.len() <= 4096, "invalid_task");
    let mut run = AgentRun::new(task.to_owned())
        .max_turns(8)
        .max_invalid_tool_call_retries(0);
    loop {
        match run.next_step()? {
            AgentRunStep::CallModel {
                prompt,
                history,
                turn,
            } => {
                ensure!(turn <= 8 && history.len() <= 14, "history_limit");
                run.advertise_tools(turn, definitions.clone());
                let body = serde_json::to_string(
                    &json!({"model":plan["model"],"history":history,"turn":turn,
                    "prompt":prompt,"tools":definitions}),
                )?;
                ensure!(body.len() <= 32768, "context_limit");
                let response = ask(json!({"kind":"model","body":body}))?;
                if response["hold"] == true {
                    ask(json!({"kind":"stream_open"}))?;
                    anyhow::bail!("cancelled")
                }
                run.model_response(model_turn(response, &names)?)?;
            }
            AgentRunStep::CallTools { mut calls } => {
                ensure!(calls.len() == 1, "unexpected_tool_batch");
                let Some(PendingToolCall::Execute(call)) = calls.pop() else {
                    anyhow::bail!("malformed_tool_call")
                };
                ensure!(names.contains(call.name().as_str()), "unregistered_tool");
                let response = ask(
                    json!({"kind":"tool","id":call.id().wire(),"name":call.name(),"args":call.arguments()}),
                )?;
                let output = response.as_str().context("invalid_tool_response")?;
                ensure!(output.len() <= 4096, "tool_output_limit");
                run.answer(call.answer(ToolResult::success(ToolOutput::text(output))))?;
            }
            AgentRunStep::Done(result) => {
                ask(json!({"kind":"done","content":[{"type":"text","text":result.output()}]}))?;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_model_cannot_install_a_tool_or_return_an_incomplete_stream() {
        let delta = json!({"tool_calls":[{"id":"x","function":{"name":"shell","arguments":"{}"}}]});
        let first = format!("data: {}", json!({"choices":[{"delta":delta}]}));
        assert!(
            model_turn(
                json!({"first":first,"last":"data: [DONE]\n\n"}),
                &BTreeSet::new()
            )
            .is_err()
        );
        let first = format!(
            "data: {}",
            json!({"choices":[{"delta":{"content":"pending"}}]})
        );
        assert!(model_turn(json!({"first":first,"last":""}), &BTreeSet::new()).is_err());
    }
}
