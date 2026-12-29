//! A private, zero-charge chat route for the connected editing trial. The site
//! enrolls one mTLS peer. No destination, credentials or provider options
//! can be supplied by an adapter or returned to the worker.
use super::{Bounds, Tool};
use crate::{
    api,
    connector::https::{Endpoint, Peer},
    contract::digest,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::Ipv4Addr, path::Path};

const PROMPT_LIMIT: u64 = 32768;
const COMPLETION_LIMIT: u64 = 2048;

pub(crate) struct Provider {
    peer: Peer,
    pin: String,
}

impl Provider {
    pub(crate) fn open(base: &Path, endpoint: Endpoint) -> Result<Self> {
        let (peer, pin) = Peer::pinned(base, endpoint)?;
        let url = reqwest::Url::parse(peer.origin())?;
        ensure!(
            url.host_str()
                .and_then(|h| h.parse::<Ipv4Addr>().ok())
                .is_some_and(|ip| ip.is_private() || ip.is_loopback()),
            "private_model_required"
        );
        let pin = digest(&("private-chat@1", pin, PROMPT_LIMIT, COMPLETION_LIMIT))?;
        Ok(Self { peer, pin })
    }

    pub(crate) fn pin(&self) -> &str {
        &self.pin
    }

    pub(crate) fn peer(&self) -> &Peer {
        &self.peer
    }

    /// Called once per durable reservation. A timeout, malformed completion
    /// or ambiguous usage does not authorize a retry or release the hold.
    pub(crate) async fn infer(
        &self,
        id: &str,
        input: &str,
        surface: &Value,
        history: &[Value],
    ) -> Result<Value> {
        let turn = Turn::new(id, input, surface, history)?;
        let (status, body) = self.peer.post("/v1/chat/completions", &turn.body).await?;
        ensure!(status == 200, "model_unavailable");
        turn.accept(body)
    }
}

fn identifier(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

struct Turn {
    body: Value,
    aliases: BTreeMap<String, Tool>,
}

impl Turn {
    /// The coordinator checks the captured surface against the live pin.
    /// Translate only those closed function schemas. Tool results are data
    /// in their own role, never system messages or provider options.
    fn new(id: &str, input: &str, surface: &Value, history: &[Value]) -> Result<Self> {
        ensure!(
            identifier(id)
                && (1..=4096).contains(&input.len())
                && history.len() <= 32
                && surface["model"] == "code-review"
                && surface.as_object().is_some_and(|s| s.len() == 2),
            "invalid_model_turn"
        );
        let mut aliases = BTreeMap::new();
        let mut tools = vec![];
        for function in surface["tools"].as_array().context("missing_model_tools")? {
            let alias = function["name"].as_str().context("invalid_model_tool")?;
            let name = alias.strip_prefix("workspace_").unwrap_or(alias);
            let schema = &function["parameters"];
            let properties = &schema["properties"];
            let limits = Bounds {
                paths: serde_json::from_value(properties["path"]["enum"].clone())?,
                recipes: serde_json::from_value(properties["recipe"]["enum"].clone())?,
            };
            let tool = Tool::bounded(name, &limits)?;
            ensure!(
                function == &json!({"name":alias,"parameters":tool.input_schema})
                    && !aliases.contains_key(name)
                    && !aliases.contains_key(&format!("workspace_{name}")),
                "invalid_model_schema"
            );
            aliases.insert(alias.to_owned(), tool);
            tools.push(json!({"type":"function","function":function}));
        }
        let mut messages = vec![json!({"role":"user","content":input})];
        for (i, record) in history.iter().enumerate() {
            let name = record["tool"]["name"]
                .as_str()
                .context("missing_tool_name")?;
            let args = &record["tool"]["arguments"];
            aliases
                .get(name)
                .context("unknown_history_tool")?
                .validate(args)?;
            let result = &record["result"];
            ensure!(result.is_object(), "missing_tool_result");
            let call = format!("call_{i}");
            messages.push(json!({"role":"assistant","content":null,"tool_calls":[{
                "id":call,"type":"function","function":{"name":name,"arguments":serde_json::to_string(args)?}
            }]}));
            messages.push(
                json!({"role":"tool","tool_call_id":call,"content":serde_json::to_string(result)?}),
            );
        }
        let mut body = json!({"model":"code-review","messages":messages,"stream":false,
            "max_completion_tokens":COMPLETION_LIMIT,
            "metadata":{"operation":id,"max_charge_micros":"0","max_prompt_tokens":PROMPT_LIMIT.to_string()}});
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
            body["parallel_tool_calls"] = json!(false);
        }
        ensure!(
            serde_json::to_vec(&body)?.len() <= 64 * 1024,
            "model_input_limit"
        );
        Ok(Self { body, aliases })
    }

    fn accept(&self, body: Value) -> Result<Value> {
        // Serde also accepts positional arrays for Rust structs. Only named
        // objects belong to this provider profile.
        ensure!(
            body["usage"].is_object()
                && body["choices"][0]["message"].is_object()
                && body["choices"][0]["message"]["tool_calls"]
                    .as_array()
                    .is_none_or(|calls| calls.iter().all(|call| call["function"].is_object())),
            "invalid_model_response"
        );
        let response_digest = digest(&body)?;
        let completion: Completion = serde_json::from_value(body)?;
        let usage = completion.usage;
        ensure!(
            identifier(&completion.id)
                && completion.object == "chat.completion"
                && completion.model == "code-review"
                && (1..=PROMPT_LIMIT).contains(&usage.prompt_tokens)
                && (1..=COMPLETION_LIMIT).contains(&usage.completion_tokens)
                && usage.total_tokens == usage.prompt_tokens + usage.completion_tokens
                && usage.charged_micros == 0,
            "invalid_model_evidence"
        );
        let [choice] = completion.choices;
        let message = choice.message;
        ensure!(
            choice.index == 0 && message.role == "assistant",
            "invalid_model_role"
        );
        let reply = match (
            choice.finish_reason.as_str(),
            message.content,
            message.tool_calls,
        ) {
            ("stop", Some(output), None) if (1..=4096).contains(&output.len()) => {
                json!({"output":output})
            }
            ("tool_calls", None, Some([call])) => {
                ensure!(
                    call.r#type == "function"
                        && identifier(&call.id)
                        && call.function.arguments.len() <= 12 * 1024,
                    "invalid_tool_call"
                );
                let name = call.function.name;
                let args = api::parse_object(call.function.arguments.as_bytes())?;
                self.aliases
                    .get(&name)
                    .context("unknown_model_tool")?
                    .validate(&args)?;
                json!({"tool":{"name":name,"arguments":args}})
            }
            _ => anyhow::bail!("invalid_model_completion"),
        };
        Ok(json!({"reply":reply,"usage":{
            "providerRequest":completion.id,"inputTokens":usage.prompt_tokens,
            "outputTokens":usage.completion_tokens,"totalTokens":usage.total_tokens,
            "chargedMicros":usage.charged_micros,"requestDigest":digest(&self.body)?,
            "responseDigest":response_digest
        }}))
    }
}

// This private provider profile has a single choice, a single call at a
// time and only two billable dimensions. Unknown counters are not zero.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    id: String,
    object: String,
    model: String,
    choices: [Choice; 1],
    usage: Usage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    charged_micros: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    index: u32,
    finish_reason: String,
    message: Message,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    content: Option<String>,
    tool_calls: Option<[Call; 1]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    r#type: String,
    function: Function,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Function {
    name: String,
    arguments: String,
}

#[cfg(test)]
mod tests;
