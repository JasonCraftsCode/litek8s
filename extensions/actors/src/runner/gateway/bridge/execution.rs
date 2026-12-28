//! One optional stateless private MCP tool. Translate the negotiated wire
//! format to the same typed operation before signing or allocating any ID.
use super::*;
use crate::contract::{OPENAPI, Proposal, digest};

pub(super) const PATH: &str = "/v1alpha1/mcp";
const VERSION: &str = "2025-06-18";
const TOOL: &str = "inventory_action";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    jsonrpc: String,
    method: String,
    id: Option<Value>,
    params: Option<Value>,
}

fn reply(id: &Value, result: Value) -> Reply {
    (200, json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn fault(id: &Value, code: i32) -> Reply {
    (
        200,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Request outside the approved tool profile"}}),
    )
}

fn tool(action: &str) -> Result<Value> {
    let mut schema =
        serde_json::from_str::<Value>(OPENAPI)?["components"]["schemas"]["Proposal"].clone();
    schema["properties"]["action"]["enum"] = json!([action]);
    if action != "inventory.lookup@1" {
        schema["properties"]["operationId"] =
            json!({"type":"string","pattern":"^[A-Za-z0-9_-]{1,128}$"});
    }
    Ok(
        json!({"name":TOOL,"description":"Submit the approved inventory input. Pending status requires independent human review. Use the same key and the returned operationId to continue.",
        "inputSchema":schema}),
    )
}
impl<T: Transport> Bridge<T> {
    pub(super) async fn mcp(&self, caller: Caller, input: Value) -> Result<Reply> {
        let req = match serde_json::from_value::<Request>(input["request"].clone()) {
            Ok(req) if req.jsonrpc == "2.0" => req,
            _ => return Ok(denied()),
        };
        let Some(projection) = input["projection"].as_str() else {
            return Ok(denied());
        };
        let keys = self.keys()?;
        let Ok(token) = signed(projection, &keys, CLUSTER, AUDIENCE, now(), 600) else {
            return Ok(denied());
        };
        let Some(attempt) = token["litek8s.dev"]["attempt"]
            .as_str()
            .filter(|s| label(s) && s.len() <= 50)
        else {
            return Ok(denied());
        };
        let proof = attest(
            &self.tenant,
            &self.placement,
            attempt,
            projection,
            &keys,
            &self.signer,
            &self.kid,
            now(),
        )?;
        let path = format!("/v1alpha1/attempts/{attempt}/readiness");
        let (status, scope) = self
            .coordinator
            .post(&path, &json!({"projection":proof,"toolScope":VERSION}))
            .await?;
        if status != 200 {
            return Ok(if status == 403 {
                denied()
            } else {
                unavailable()
            });
        }
        let a: Assignment = serde_json::from_value(scope["assignment"].clone())?;
        ensure!(
            a.tenant == self.tenant
                && a.placement == self.placement
                && a.attempt == attempt
                && a.is_ready(now()),
            "inactive assignment"
        );
        projected(&a, projection, &self.keys()?, now())?;
        let action = scope["action"]
            .as_str()
            .filter(|s| {
                matches!(
                    *s,
                    "inventory.reserve@1" | "support.reserveOwnOrder@1" | "inventory.lookup@1"
                )
            })
            .context("unknown catalog action")?;
        let params = req.params.unwrap_or_else(|| json!({}));
        if req.method == "notifications/initialized" && req.id.is_none() && params == json!({}) {
            return Ok((202, Value::Null));
        }
        let Some(id) = req
            .id
            .filter(|v| v.is_i64() || v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128))
        else {
            return Ok(denied());
        };
        match req.method.as_str() {
            "initialize"
                if params["protocolVersion"] == VERSION
                    && params["capabilities"].is_object()
                    && params["clientInfo"]["name"].is_string()
                    && params["clientInfo"]["version"].is_string() =>
            {
                Ok(reply(
                    &id,
                    json!({"protocolVersion":VERSION,"capabilities":{"tools":{}},
                    "serverInfo":{"name":"actors-inventory","version":env!("CARGO_PKG_VERSION")}}),
                ))
            }
            "tools/list" if params == json!({}) => Ok(reply(&id, json!({"tools":[tool(action)?]}))),
            "tools/call"
                if params["name"] == TOOL && params.as_object().is_some_and(|v| v.len() == 2) =>
            {
                let mut args = params["arguments"].clone();
                let Some(map) = args.as_object_mut() else {
                    return Ok(fault(&id, -32602));
                };
                let continuation = map.remove("operationId");
                let Ok(proposal) = serde_json::from_value::<Proposal>(args) else {
                    return Ok(fault(&id, -32602));
                };
                if proposal.validate().is_err()
                    || proposal.action != action
                    || digest(&proposal)? != scope["proposalDigest"]
                    || continuation.as_ref().is_some_and(|v| {
                        action == "inventory.lookup@1"
                            || !v.as_str().is_some_and(crate::api::valid_id)
                    })
                {
                    return Ok(fault(&id, -32602));
                }
                let mut request = json!({"attempt":attempt,"proposal":proposal});
                if let Some(operation) = continuation {
                    request["operationId"] = operation;
                }
                let (code, result) = self
                    .forward(
                        caller,
                        "POST",
                        OPERATIONS,
                        json!({"projection":projection,"request":request}),
                    )
                    .await?;
                Ok(reply(
                    &id,
                    json!({"isError":code>=400,"structuredContent":result,
                    "content":[{"type":"text","text":serde_json::to_string(&result)?}]}),
                ))
            }
            "ping" if params == json!({}) => Ok(reply(&id, json!({}))),
            _ => Ok(fault(&id, -32601)),
        }
    }
}
