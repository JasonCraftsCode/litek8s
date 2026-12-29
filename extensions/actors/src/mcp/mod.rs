//! Stateless Streamable HTTP. Each request gets a new rmcp service bound to
//! the verified TLS peer. No session handle, HTTP forwarding or bearer reuse.

pub(crate) mod modern;
use std::sync::Arc;

use axum::{body::Body, extract::Request, http::StatusCode, response::Response};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerInfo, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};

use serde_json::{Value, json};

use crate::{
    api::{App, Caller, Peer, Reply, error, valid_id},
    contract::OPENAPI,
};

pub(crate) fn authorized(caller: &Caller) -> bool {
    matches!(caller.role.as_str(), "requester" | "service" | "reviewer")
}

pub(crate) async fn handle(
    app: Arc<App>,
    caller: Caller,
    peer: Peer,
    request: Request,
    mut message: Value,
) -> Result<Response, Reply> {
    if modern::management(request.headers(), &mut message)? {
        return modern::serve(app, peer, caller.role == "reviewer", message).await;
    }
    let invalid = || error(StatusCode::BAD_REQUEST, "invalid_mcp_request");
    let method = message["method"].as_str().ok_or_else(invalid)?;
    if message["jsonrpc"] != "2.0"
        || !matches!(
            method,
            "initialize" | "notifications/initialized" | "ping" | "tools/list" | "tools/call"
        )
        || message["params"].get("task").is_some()
        || message.get("result").is_some()
        || message.get("error").is_some()
    {
        return Err(invalid());
    }
    let version = if method == "initialize" {
        message["params"]["protocolVersion"]
            .as_str()
            .ok_or_else(invalid)?
    } else {
        request
            .headers()
            .get("mcp-protocol-version")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(invalid)?
    };
    let version = match version {
        "2025-06-18" => ProtocolVersion::V_2025_06_18,
        "2025-11-25" => ProtocolVersion::V_2025_11_25,
        _ => return Err(error(StatusCode::BAD_REQUEST, "unsupported_mcp_version")),
    };
    let config = StreamableHttpServerConfig::default()
        .with_stateful_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(app.hosts.clone())
        .with_allowed_origins(app.origins.clone());
    let tools = Tools {
        app,
        peer,
        version,
        read_only: caller.role == "reviewer",
    };
    let service = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let response = service.handle(request).await;
    if response.status().is_server_error() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"));
    }
    if response.status().is_client_error() {
        return Err(error(response.status(), "invalid_mcp_request"));
    }
    Ok(response.map(Body::new))
}

#[derive(Clone)]
struct Tools {
    app: Arc<App>,
    peer: Peer,
    version: ProtocolVersion,
    read_only: bool,
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_protocol_version(self.version.clone())
            .with_server_info(Implementation::new(
                "litek8s-actors",
                env!("CARGO_PKG_VERSION"),
            ))
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if request.is_some_and(|r| r.cursor.is_some()) {
            return Err(ErrorData::invalid_params("Unknown cursor", None));
        }
        catalog(self.read_only)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        invoke(&self.app, &self.peer, self.read_only, request).await
    }
}
fn catalog(read_only: bool) -> Result<ListToolsResult, ErrorData> {
    let mut tools = Vec::new();
    if !read_only {
        let mut document: Value = serde_json::from_str(OPENAPI)
            .map_err(|_| ErrorData::internal_error("Catalog unavailable", None))?;
        let review = document["components"]["schemas"]["ReviewRun"].take();
        let proposal = document["components"]["schemas"]["Proposal"].take();
        let schema = proposal
            .as_object()
            .ok_or_else(|| ErrorData::internal_error("Missing proposal schema", None))?;
        let preview = json!({
            "type":"object", "oneOf":[schema,review,{
                "type":"object","required":["profile"],"additionalProperties":false,
                "properties":{
                    "profile":{"type":"string","enum":["action","review","test","plugin"]},
                    "harness":{"type":"string"},
                    "tools":{"type":"array","items":{"type":"string"}}
                }
            }]
        });
        tools.push(Tool::new(
            "access_preview",
            "Preview an environment or an operation's permissions, review and costs.",
            preview.as_object().expect("static preview schema").clone(),
        ));
        tools.push(Tool::new(
            "operation_propose",
            "Propose an operation for review. This cannot issue a dispatch.",
            schema.clone(),
        ));
    }
    let read = json!({
        "type":"object", "properties":{"id":{"type":"string","pattern":"^[a-zA-Z0-9_-]{1,128}$"}},
        "required":["id"], "additionalProperties":false
    });
    let schema = read.as_object().expect("static object schema");
    tools.push(Tool::new(
        "request_get",
        "Inspect a request and its review state.",
        schema.clone(),
    ));
    tools.push(Tool::new(
        "operation_get",
        "Inspect operation status and receipts.",
        schema.clone(),
    ));
    Ok(ListToolsResult::with_all_items(tools))
}
async fn invoke(
    app: &Arc<App>,
    peer: &Peer,
    read_only: bool,
    request: CallToolRequestParams,
) -> Result<CallToolResult, ErrorData> {
    let invalid = || ErrorData::invalid_params("Invalid tool or arguments", None);
    let args = request.arguments.ok_or_else(invalid)?;
    let (method, path, body) = match request.name.as_ref() {
        "access_preview" if !read_only => (
            "POST",
            "/v1alpha1/access/preview".into(),
            Value::Object(args),
        ),
        "operation_propose" if !read_only => {
            ("POST", "/v1alpha1/operations".into(), Value::Object(args))
        }
        "operation_get" | "request_get" if args.len() == 1 => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| valid_id(id))
                .ok_or_else(invalid)?;
            let resource = if request.name == "operation_get" {
                "operations"
            } else {
                "requests"
            };
            ("GET", format!("/v1alpha1/{resource}/{id}"), json!({}))
        }
        _ => return Err(invalid()),
    };
    let (status, value) = app
        .clone()
        .invoke_tool(peer.clone(), method, &path, body)
        .await;
    Ok(if status.is_success() {
        CallToolResult::structured(value)
    } else {
        CallToolResult::structured_error(value)
    })
}
