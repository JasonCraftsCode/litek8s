//! MCP 2026-07-28 stateless HTTP binding. The transport metadata is checked
//! and discarded before translation. Neither clientInfo nor capabilities
//! establish an identity or authorize any tool.
use super::*;
use axum::http::{HeaderMap, header};
pub(crate) const VERSION: &str = "2026-07-28";
const PROTOCOL: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
pub(crate) const EXECUTION: &[&str] = &[VERSION, "2025-06-18"];
const MANAGEMENT: &[&str] = &[VERSION, "2025-11-25", "2025-06-18"];

fn rpc_error(id: &Value, code: i32, text: &str) -> Reply {
    let status = if code == -32601 {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    (
        status,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":text}}),
    )
}
fn ascii<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut all = headers.get_all(key).iter();
    let first = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(first)
}
pub(crate) fn validate(
    headers: &HeaderMap,
    msg: &mut Value,
    versions: &[&str],
) -> Result<bool, Reply> {
    let id = &msg["id"];
    let mismatch = || rpc_error(id, -32020, "Header mismatch");
    let version = ascii(headers, "mcp-protocol-version").ok_or_else(mismatch)?;
    if !versions.contains(&version) {
        let mut error = rpc_error(id, -32022, "Unsupported protocol version");
        error.1["error"]["data"] = json!({"supported":versions,"requested":version});
        return Err(error);
    }
    let method = msg["method"].as_str().unwrap_or_default();
    let params = &msg["params"];
    let meta = &params["_meta"];
    if version != VERSION {
        if [PROTOCOL, CLIENT, CAPS]
            .iter()
            .any(|k| meta.get(*k).is_some())
            || headers.contains_key("mcp-method")
            || headers.contains_key("mcp-name")
            || (method == "initialize" && params["protocolVersion"] != version)
        {
            return Err(mismatch());
        }
        return Ok(false);
    }
    let accept = ascii(headers, header::ACCEPT.as_str()).unwrap_or_default();
    if meta[PROTOCOL] != VERSION
        || ascii(headers, "mcp-method") != Some(method)
        || !["application/json", "text/event-stream"]
            .iter()
            .all(|mime| accept.split(',').any(|part| part.trim() == *mime))
        || headers
            .keys()
            .any(|key| key.as_str().starts_with("mcp-param-"))
        || match method {
            "tools/call" | "prompts/get" => {
                ascii(headers, "mcp-name").is_none_or(|name| params["name"] != name)
            }
            "resources/read" => ascii(headers, "mcp-name").is_none_or(|name| params["uri"] != name),
            _ => headers.contains_key("mcp-name"),
        }
    {
        return Err(mismatch());
    }
    if msg["jsonrpc"] != "2.0"
        || msg.as_object().is_none_or(|m| m.len() != 4)
        || !(id.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128) || id.is_i64())
        || method.is_empty()
        || !meta[CAPS].is_object()
        || !["name", "version"].iter().all(|k| {
            meta[CLIENT][k]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 128)
        })
    {
        return Err(rpc_error(id, -32600, "Invalid request"));
    }
    let fields = match method {
        "server/discover" | "tools/list" | "ping" => 1,
        "tools/call" if params["arguments"].is_object() => {
            3 + usize::from(versions == EXECUTION && params["requestState"].is_string())
        }
        "tools/call" => return Err(rpc_error(id, -32602, "Invalid arguments")),
        _ => return Err(rpc_error(id, -32601, "Method not found")),
    };
    if params.as_object().is_none_or(|m| m.len() != fields) {
        return Err(rpc_error(id, -32602, "Unsupported parameters"));
    }
    msg["params"]
        .as_object_mut()
        .expect("checked above")
        .remove("_meta");
    Ok(true)
}

pub(crate) fn discovery(name: &str, versions: &[&str]) -> Value {
    json!({"supportedVersions":versions,"capabilities":{"tools":{}},
      "_meta":{"io.modelcontextprotocol/serverInfo":{"name":name,"version":env!("CARGO_PKG_VERSION")}}})
}

pub(super) async fn serve(
    app: Arc<App>,
    peer: Peer,
    read_only: bool,
    msg: Value,
) -> Result<Response, Reply> {
    let id = &msg["id"];
    let mut result = match msg["method"].as_str() {
        Some("server/discover") => discovery("litek8s-actors", MANAGEMENT),
        Some("ping") => json!({}),
        Some("tools/list") => {
            json!(catalog(read_only).map_err(|_| rpc_error(id, -32603, "Catalog unavailable"))?)
        }
        Some("tools/call") => {
            let request = serde_json::from_value(msg["params"].clone())
                .map_err(|_| rpc_error(id, -32602, "Invalid arguments"))?;
            json!(
                invoke(&app, &peer, read_only, request)
                    .await
                    .map_err(|_| rpc_error(id, -32602, "Invalid tool or arguments"))?
            )
        }
        _ => return Err(rpc_error(id, -32601, "Method not found")),
    };
    result["resultType"] = json!("complete");
    Ok(crate::api::response((
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"result":result}),
    )))
}

pub(super) fn management(headers: &HeaderMap, msg: &mut Value) -> Result<bool, Reply> {
    validate(headers, msg, MANAGEMENT)
}
