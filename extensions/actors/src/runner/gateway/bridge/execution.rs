//! One optional stateless private MCP tool. Translate the negotiated wire
//! format to the same typed operation before allocating any ID.
use super::*;
use crate::contract::{OPENAPI, Proposal, digest};
use crate::mcp::modern;

pub(super) const PATH: &str = "/v1alpha1/mcp";
const VERSION: &str = "2025-06-18";
const CONTINUATION: &str = "litek8s.dev/actors/inventory/mcp/2026-07-28";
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

fn tool(action: &str, current: bool) -> Result<Value> {
    let mut schema =
        serde_json::from_str::<Value>(OPENAPI)?["components"]["schemas"]["Proposal"].clone();
    schema["properties"]["action"]["enum"] = json!([action]);
    if !current && action != "inventory.lookup@1" {
        schema["properties"]["operationId"] =
            json!({"type":"string","pattern":"^[A-Za-z0-9_-]{1,128}$"});
    }
    Ok(
        json!({"name":TOOL,"description": if current {"Submit the approved inventory input. On interruption wait for independent human review before repeating the same call with the returned request state."} else {"Submit the approved inventory input. Pending status requires independent human review. Use the same key and the returned operationId to continue."},
        "inputSchema":schema}),
    )
}
impl<T: Transport, C: Transport> Bridge<T, C> {
    pub(super) async fn mcp(&self, caller: Caller, input: Value) -> Result<Reply> {
        let Some(protocol) = input["protocol"]
            .as_str()
            .filter(|p| modern::EXECUTION.contains(p))
        else {
            return Ok(denied());
        };
        let current = protocol == modern::VERSION;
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
        let Ok(proof) =
            Projection::verify(&self.tenant, &self.placement, attempt, token.clone(), now())
        else {
            // A valid signature alone cannot bind a Secret, old route or
            // different account to this workload. Match the HTTP refusal.
            return Ok(denied());
        };
        let path = format!("/v1alpha1/attempts/{attempt}/readiness");
        let (status, scope) = self
            .coordinator
            .post(
                &path,
                &json!({"toolScope":protocol}),
                Some(Handoff::Readiness(&proof)),
            )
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
        let mut params = req.params.unwrap_or_else(|| json!({}));
        if req.method == "notifications/initialized" && req.id.is_none() && params == json!({}) {
            return Ok((202, Value::Null));
        }
        let Some(id) = req
            .id
            .filter(|v| v.is_i64() || v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128))
        else {
            return Ok(denied());
        };
        let state = params
            .as_object_mut()
            .and_then(|m| m.remove("requestState"));
        if state.is_some() && (!current || req.method != "tools/call") {
            return Ok(fault(&id, -32602));
        }
        let reply = |id: &Value, mut result: Value| {
            if current {
                result["resultType"] = json!("complete");
            }
            reply(id, result)
        };
        match req.method.as_str() {
            "server/discover" if current && params == json!({}) => Ok(reply(
                &id,
                modern::discovery("actors-inventory", modern::EXECUTION),
            )),
            "initialize"
                if !current
                    && params["protocolVersion"] == VERSION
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
            "tools/list" if params == json!({}) => {
                Ok(reply(&id, json!({"tools":[tool(action,current)?]})))
            }
            "tools/call"
                if params["name"] == TOOL && params.as_object().is_some_and(|v| v.len() == 2) =>
            {
                let mut args = params["arguments"].clone();
                let Some(map) = args.as_object_mut() else {
                    return Ok(fault(&id, -32602));
                };
                let mut continuation = map.remove("operationId");
                if current && continuation.is_some() {
                    return Ok(fault(&id, -32602));
                }
                let binding = digest(&(
                    &a.tenant,
                    &a.placement,
                    &a.run,
                    a.generation,
                    &a.attempt,
                    &a.job_uid,
                    &a.pod_uid,
                    &scope["proposalDigest"],
                    TOOL,
                    protocol,
                ))?;
                let (signer, kid) = self
                    .continuation
                    .as_ref()
                    .context("missing MCP continuation signer")?;
                if let Some(opaque) = state {
                    let mut key = serde_json::to_value(jsonwebtoken::jwk::Jwk::from_encoding_key(
                        signer,
                        Algorithm::ES256,
                    )?)?;
                    key["kid"] = json!(kid);
                    let Ok(claims) = signed(
                        opaque.as_str().unwrap_or_default(),
                        &json!({"keys":[key]}),
                        GATEWAY,
                        CONTINUATION,
                        now(),
                        300,
                    ) else {
                        return Ok(fault(&id, -32602));
                    };
                    if claims["binding"] != binding || claims["previous"] == digest(&id)? {
                        return Ok(fault(&id, -32602));
                    }
                    continuation = Some(claims["operationId"].clone());
                }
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
                // A continuation names a pending operation. It is never a
                // vote, capability, or substitute for checking live authority.
                if current && code == 202 && result["status"] == "pending" {
                    let operation = result["operationId"]
                        .as_str()
                        .filter(|s| crate::api::valid_id(s))
                        .context("missing operation")?;
                    let time = now();
                    let expiry = a
                        .deadline
                        .min(time + 300)
                        .min(result["expires"].as_i64().unwrap_or(i64::MAX));
                    ensure!(expiry > time, "expired continuation");
                    let mut header = Header::new(Algorithm::ES256);
                    header.kid = Some(kid.clone());
                    let state = encode(
                        &header,
                        &json!({"iss":GATEWAY,"aud":[CONTINUATION],"iat":time,"nbf":time,"exp":expiry,
                         "binding":binding,"previous":digest(&id)?,"operationId":operation}),
                        signer,
                    )?;
                    return Ok((
                        200,
                        json!({"jsonrpc":"2.0","id":id,"result":{"resultType":"input_required","requestState":state}}),
                    ));
                }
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
