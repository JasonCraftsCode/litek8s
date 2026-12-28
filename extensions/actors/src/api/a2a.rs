//! Deliberately narrow A2A 1.0 JSON-RPC binding for the private inbox.
//! Only canonical management requests enter the shared operation handlers.
//! Client messages, context IDs and task IDs never act as credentials.
mod push;
use super::*;
use crate::contract::{Proposal, digest};
use std::collections::BTreeSet;

pub(super) const PATH: &str = "/v1alpha1/a2a";
pub(super) const CARD: &str = "/v1alpha1/a2a/card";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    authority: String,
    requesters: BTreeSet<String>,
    callback: Option<push::Settings>,
    #[serde(skip)]
    worker: Option<push::Worker>,
}
impl Profile {
    pub(super) fn check(&mut self, cfg: &Config, base: &Path) -> Result<()> {
        ensure!(
            cfg.purpose == Purpose::Management
                && cfg.allowed_hosts.contains(&self.authority)
                && !self.requesters.is_empty()
                && self.requesters.iter().all(|id| cfg
                    .identities
                    .iter()
                    .any(|i| &i.subject == id && i.role == "requester")),
            "A2A requires a private authority and enrolled requesters"
        );
        if let Some(callback) = &self.callback {
            ensure!(
                self.requesters.contains(&callback.subject),
                "unregistered notification recipient"
            );
            self.worker = Some(push::Worker::prepare(callback, cfg, base)?);
        }
        Ok(())
    }
    pub(super) fn pushes(&self) -> bool {
        self.worker.is_some()
    }
    pub(super) async fn run(&self, app: &Arc<App>) -> Result<()> {
        self.worker
            .as_ref()
            .context("missing notification worker")?
            .run(app)
            .await
    }
    fn card(&self, caller: &Caller) -> Value {
        json!({"name":"Inventory review","description":"Propose an inventory reservation and follow independent review.",
            "version":env!("CARGO_PKG_VERSION"),"supportedInterfaces":[{"url":format!("https://{}{PATH}",self.authority),
            "protocolBinding":"JSONRPC","protocolVersion":"1.0"}],
            "capabilities":{"streaming":false,"pushNotifications":self.worker.as_ref().is_some_and(|worker|worker.matches(caller))},
            "defaultInputModes":["application/json"],"defaultOutputModes":["application/json"],
            "skills":[{"id":"inventory.reserve@1","name":"Reservation review","description":"Request human review","tags":["inventory"]}],
            "securitySchemes":{"private":{"mtlsSecurityScheme":{}}},"securityRequirements":[{"schemes":{"private":{"list":[]}}}]})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rpc {
    jsonrpc: String,
    method: String,
    id: Value,
    params: Value,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    message: Message,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Message {
    role: String,
    message_id: String,
    context_id: Option<String>,
    task_id: Option<String>,
    parts: [Data; 1],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    data: Proposal,
}

fn success(id: &Value, value: Value) -> Reply {
    (
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"result":value}),
    )
}
fn fault(id: &Value, code: i32) -> Reply {
    (
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Task or operation unavailable"}}),
    )
}

fn context(c: &Caller, id: &str) -> Result<String> {
    digest(&("a2a/1.0", &c.tenant, &c.subject, id))
}
fn task(c: &Caller, op: &Value) -> Result<Value> {
    let id = op["operationId"]
        .as_str()
        .filter(|id| valid_id(id))
        .context("operation ID")?;
    if !c.fresh {
        return Ok(
            json!({"id":id,"contextId":context(c,id)?,"status":{"state":"TASK_STATE_AUTH_REQUIRED"}}),
        );
    }
    let state = match op["status"].as_str() {
        Some("cancelled") => "TASK_STATE_CANCELED",
        Some("pending") => "TASK_STATE_INPUT_REQUIRED",
        Some("approved" | "completed" | "closed") => "TASK_STATE_COMPLETED",
        Some("denied" | "refused") => "TASK_STATE_REJECTED",
        Some("unknown" | "reserved" | "billing_pending") => "TASK_STATE_WORKING",
        _ => "TASK_STATE_FAILED",
    };
    // Completion here covers the review request only. Never signal a
    // provider effect for an approval or replace unknown by cancellation.
    Ok(
        json!({"id":id,"contextId":context(c,id)?,"status":{"state":state},
        "metadata":{"operationStatus":op["status"],"revision":op["revision"],"reviewDigest":op["digest"],
        "cancelRequested":op["cancelled"],"effectConfirmed":op["status"]=="completed"}}),
    )
}
fn eligible(v: &Value) -> bool {
    v["intent"]["attempt"] == "management"
        && v["intent"]["proposal"]["action"] == "inventory.reserve@1"
        && v["intent"].get("run").is_none()
}
async fn lookup(app: &Arc<App>, peer: &Peer, id: &str) -> Option<Value> {
    if !valid_id(id) {
        return None;
    }
    let (status, v) = app
        .clone()
        .invoke_tool(
            peer.clone(),
            "GET",
            &format!("/v1alpha1/operations/{id}"),
            json!({}),
        )
        .await;
    (status.is_success() && eligible(&v)).then_some(v)
}
async fn rpc(app: &Arc<App>, peer: Peer, c: &Caller, req: Rpc) -> Result<Reply> {
    let id = &req.id;
    let invalid = || fault(id, -32602);
    let absent = || fault(id, -32001);
    let params = req.params;
    match req.method.as_str() {
        "CreateTaskPushNotificationConfig"
        | "GetTaskPushNotificationConfig"
        | "ListTaskPushNotificationConfigs"
        | "DeleteTaskPushNotificationConfig" => {
            let Some(worker) = app
                .a2a
                .as_ref()
                .and_then(|cfg| cfg.worker.as_ref())
                .filter(|w| w.matches(c))
            else {
                return Ok(fault(id, -32003));
            };
            worker
                .configure(app, peer, c, id, &req.method, params)
                .await
        }
        "SendMessage" => {
            let Ok(Send { message: m }) = serde_json::from_value(params) else {
                return Ok(invalid());
            };
            let [Data { data: p }] = m.parts;
            if m.role != "ROLE_USER"
                || p.action != "inventory.reserve@1"
                || p.validate().is_err()
                || p.request_key != m.message_id
                || m.task_id.is_some() != m.context_id.is_some()
            {
                return Ok(invalid());
            }
            if !c.fresh && m.task_id.is_none() {
                return Ok(forbidden());
            }
            let op = if let Some(task_id) = m.task_id {
                let Some(op) = lookup(app, &peer, &task_id).await else {
                    return Ok(absent());
                };
                if m.context_id != Some(context(c, &task_id)?)
                    || op["intent"]["proposal"] != json!(p)
                {
                    return Ok(invalid());
                }
                // A repeated request after an interruption can observe
                // independent review. A message cannot supply a human vote.
                op
            } else {
                let (status, op) = app
                    .clone()
                    .invoke_tool(peer, "POST", "/v1alpha1/operations", json!(p))
                    .await;
                if !status.is_success() || !eligible(&op) {
                    return Ok(absent());
                }
                op
            };
            Ok(success(id, json!({"task":task(c,&op)?})))
        }
        "GetTask" | "CancelTask" => {
            let Some(key) = params["id"]
                .as_str()
                .filter(|_| params.as_object().is_some_and(|p| p.len() == 1))
            else {
                return Ok(invalid());
            };
            let Some(mut op) = lookup(app, &peer, key).await else {
                return Ok(absent());
            };
            if !c.fresh {
                return Ok(success(id, task(c, &op)?));
            }
            if req.method == "CancelTask" && op["cancelled"] != true {
                if op["status"] != "pending" {
                    return Ok(fault(id, -32002));
                }
                let (status, answer) = app
                    .clone()
                    .invoke_tool(
                        peer,
                        "POST",
                        &format!("/v1alpha1/runs/{key}/cancel"),
                        json!({"revision":op["revision"]}),
                    )
                    .await;
                if !status.is_success() {
                    return Ok(fault(id, -32002));
                }
                op = answer;
            }
            Ok(success(id, task(c, &op)?))
        }
        "ListTasks" if params == json!({}) && c.fresh => {
            let (code, reply) = app
                .clone()
                .invoke_tool(peer, "GET", "/v1alpha1/requests", json!({}))
                .await;
            if !code.is_success() {
                return Ok(absent());
            }
            let tasks = reply["items"]
                .as_array()
                .context("inbox")?
                .iter()
                .filter(|op| eligible(op))
                .map(|op| task(c, op))
                .collect::<Result<Vec<_>>>()?;
            Ok(success(
                id,
                json!({"tasks":tasks,"pageSize":100,"totalSize":tasks.len(),"nextPageToken":""}),
            ))
        }
        _ => Ok(fault(id, -32601)),
    }
}

pub(super) async fn handle(
    app: &Arc<App>,
    peer: Peer,
    c: &Caller,
    request: &http::request::Parts,
    body: Value,
) -> Reply {
    let Some(cfg) = &app.a2a else {
        return forbidden();
    };
    let headers = &request.headers;
    if c.role != "requester"
        || !cfg.requesters.contains(&c.subject)
        || !app.directory.enabled(c)
        || headers[header::HOST] != cfg.authority
        || headers.contains_key(header::ORIGIN)
        || peer.proof.is_some()
    {
        return forbidden();
    }
    let (code, access) = app
        .clone()
        .invoke_tool(peer.clone(), "GET", CARD, json!({}))
        .await;
    if !code.is_success() || access["available"] != true {
        return forbidden();
    }
    if request.uri.path() == CARD && request.method == Method::GET {
        return (StatusCode::OK, cfg.card(c));
    }
    if request.uri.path() != PATH
        || request.method != Method::POST
        || headers.get_all("a2a-version").iter().count() != 1
        || headers["a2a-version"] != "1.0"
    {
        return forbidden();
    }
    let Ok(req) = serde_json::from_value::<Rpc>(body) else {
        return fault(&Value::Null, -32600);
    };
    if req.jsonrpc != "2.0"
        || !(req.id.is_i64()
            || req
                .id
                .as_str()
                .is_some_and(|id| !id.is_empty() && id.len() <= 128))
    {
        return fault(&Value::Null, -32600);
    }
    rpc(app, peer, c, req)
        .await
        .unwrap_or_else(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_context_never_grants_access_or_erases_an_unknown_effect() -> Result<()> {
        let mut caller = Caller {
            tenant: "one".into(),
            role: "requester".into(),
            subject: "user/ana".into(),
            fresh: false,
        };
        let lost = json!({"operationId":"same","cancelled":true,"status":"unknown","revision":3,"digest":"reviewed"});
        let interrupted = task(&caller, &lost)?;
        assert_eq!(interrupted["status"]["state"], "TASK_STATE_AUTH_REQUIRED");
        assert!(interrupted.get("metadata").is_none());
        caller.fresh = true;
        let resumed = task(&caller, &lost)?;
        assert_eq!(resumed["status"]["state"], "TASK_STATE_WORKING");
        assert_eq!(resumed["metadata"]["cancelRequested"], true);
        assert_eq!(resumed["metadata"]["effectConfirmed"], false);
        assert_eq!(interrupted["contextId"], resumed["contextId"]);
        caller.tenant = "two".into();
        assert_ne!(task(&caller, &lost)?["contextId"], resumed["contextId"]);
        Ok(())
    }
}
