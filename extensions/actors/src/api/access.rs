//! Route eligibility only. The handler checks object access, grants, review
//! integrity and current authority identically for REST and MCP.
use std::sync::Arc;

use super::{Endpoint, Peer};
use anyhow::Result;
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{App, Caller, Reply, error, forbidden, now, unavailable};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Purpose {
    #[default]
    Management,
    #[serde(skip)]
    Internal,
    Connector,
    Bridge,
    Inventory,
}

pub(crate) fn allowed(purpose: Purpose, caller: &Caller, method: &str, path: &str) -> bool {
    let Some(path) = path.strip_prefix("/v1alpha1/") else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    if parts.iter().any(|part| !super::valid_id(part)) {
        return false;
    }
    let role = caller.role.as_str();
    match (purpose, method, parts.as_slice()) {
        (
            Purpose::Inventory,
            "POST",
            [
                "inventory",
                "deliver" | "lookup" | "stock" | "snapshot" | "list" | "close",
            ],
        ) => role == "connector",
        (Purpose::Bridge, "POST", ["operations" | "mcp"]) => {
            role == "gateway" && caller.subject == "service/agentgateway"
        }
        (Purpose::Connector, "POST", ["operations"]) => role == "gateway",
        (Purpose::Internal, "POST", ["attempts", _, "readiness"]) => role == "gateway",
        (Purpose::Internal, "POST", ["events"]) => {
            role == "verifier" && caller.subject == "service/verifier"
        }
        (Purpose::Management, "GET", ["events"])
        | (
            Purpose::Management,
            "POST",
            ["operations"] | ["runs", _, "cancel"] | ["access", "preview"],
        ) if role == "supervisor" => !caller.subject.starts_with("user/") || caller.fresh,
        (Purpose::Management, "POST", ["access", "preview"])
            if matches!(role, "operator" | "owner" | "reviewer") =>
        {
            caller.fresh
        }
        (Purpose::Internal, "GET", ["assignments"]) => {
            role == "runner" || (role == "verifier" && caller.subject == "service/verifier")
        }
        (Purpose::Internal, "POST", ["attempts", _, "observations"]) => role == "runner",
        (Purpose::Internal, "POST", ["operations"] | ["operations", _, "claim" | "receipts"]) => {
            role == "connector"
        }
        (Purpose::Management, "GET", ["external"]) => role == "operator",
        (Purpose::Management, "POST", ["external", "enroll"]) => role == "operator",
        (Purpose::Management, "POST", ["external", "accept"]) => role == "owner" && caller.fresh,
        (Purpose::Management, "POST", ["external", "revoke"]) => {
            matches!(role, "operator" | "owner")
        }
        (Purpose::Management, "POST", ["external", "preview"]) => {
            matches!(role, "externalAgent" | "externalCaller")
        }
        (Purpose::Management, "GET", ["a2a", "card"]) => role == "requester",
        (Purpose::Management, "POST", ["invitations"]) => role == "operator",
        (Purpose::Management, "POST", ["invitations", "accept"] | ["ownership", _, "accept"]) => {
            role == "owner"
        }
        (Purpose::Management, "POST", ["actors", "support", "changes"]) => {
            matches!(
                role,
                "operator" | "owner" | "reviewer" | "service" | "recovery" | "requester"
            )
        }
        (Purpose::Management, "POST", ["actors"] | ["actors", _, "changes"]) => {
            matches!(role, "operator" | "owner")
        }
        (Purpose::Management, "POST", ["access", "preview"] | ["operations"] | ["runs"]) => {
            matches!(role, "requester" | "service")
        }
        (
            Purpose::Management,
            "GET",
            ["runs", _] | ["operations", _] | ["requests"] | ["requests", _],
        ) => matches!(
            role,
            "requester" | "service" | "reviewer" | "owner" | "operator"
        ),
        (Purpose::Management, "POST", ["requests", _, "correct"]) => role == "requester",
        (Purpose::Management, "POST", ["requests", _, "decisions"]) => {
            matches!(role, "reviewer" | "owner" | "requester")
        }
        (Purpose::Management, "POST", ["runs", _, "cancel"]) => {
            matches!(role, "operator" | "requester" | "owner")
        }
        (Purpose::Management | Purpose::Connector, "POST", ["operations", _, "close"]) => {
            role == "recovery"
        }
        (Purpose::Management, "GET", ["operations", _, "evidence"]) => {
            caller.fresh && matches!(role, "owner" | "reviewer")
        }
        (Purpose::Management, "GET", ["events"])
        | (Purpose::Management, "POST", ["operations", _, "acknowledge"])
            if role == "auditor" =>
        {
            caller.subject == "service/auditor"
        }
        (Purpose::Management, "GET", ["events"] | ["integrations"]) => {
            matches!(role, "operator" | "owner")
        }
        _ => false,
    }
}

fn single_string<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    let object = body.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object.get(key)?.as_str()
}

impl App {
    pub(crate) async fn invoke_tool(
        self: Arc<Self>,
        peer: Peer,
        method: &str,
        path: &str,
        body: Value,
    ) -> Reply {
        self.dispatch(Purpose::Management, peer, method, path, body)
            .await
    }

    pub(super) async fn dispatch(
        self: Arc<Self>,
        purpose: Purpose,
        peer: Peer,
        method: &str,
        path: &str,
        body: Value,
    ) -> Reply {
        // Refuse excess work before enqueueing it. A timed-out or disconnected
        // client cannot release its permit while blocking work is still running.
        let reserved = method == "POST"
            && [
                "/cancel",
                "/close",
                "/receipts",
                "/lookup",
                "/snapshot",
                "/list",
            ]
            .iter()
            .any(|suffix| path.ends_with(suffix));
        let slots = if reserved {
            &self.recovery
        } else {
            &self.normal
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            return error(StatusCode::TOO_MANY_REQUESTS, "busy");
        };
        let (method, path) = (method.to_owned(), path.to_owned());
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            self.apply(purpose, &peer, &method, &path, body)
        })
        .await;
        match result {
            Ok(Ok(reply)) => reply,
            _ => unavailable(),
        }
    }

    fn enrollment<T>(
        &self,
        tenant: &str,
        now: u64,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        match &self.handler {
            Endpoint::Local(_) => action(),
            Endpoint::Site(site) => site.enrollment(tenant, now, action),
        }
    }

    fn apply(
        &self,
        purpose: Purpose,
        peer: &Peer,
        method: &str,
        path: &str,
        body: Value,
    ) -> Result<Reply> {
        let leaf = peer.leaf.as_ref();
        let now = now()?;
        let Some(caller) = self.directory.resolve(leaf, now) else {
            return Ok(forbidden());
        };
        if !allowed(purpose, &caller, method, path) {
            return Ok(forbidden());
        }
        match path {
            "/v1alpha1/invitations" => {
                let Some(subject) = single_string(&body, "subject") else {
                    return Ok(forbidden());
                };
                let Some((token, expires_at)) = self.enrollment(&caller.tenant, now, || {
                    self.directory.invite(&caller, subject, now)
                })?
                else {
                    return Ok(forbidden());
                };
                return Ok((
                    StatusCode::OK,
                    json!({"token":token,"expiresAt":expires_at}),
                ));
            }
            "/v1alpha1/invitations/accept" => {
                let Some(token) = single_string(&body, "token") else {
                    return Ok(forbidden());
                };
                if !self.enrollment(&caller.tenant, now, || {
                    self.directory.accept(&caller, leaf, token, now)
                })? {
                    return Ok(forbidden());
                }
                return Ok((StatusCode::OK, json!({"accepted":true})));
            }
            _ => {}
        }
        let preflight = path == "/v1alpha1/integrations" && caller.role == "operator";
        let containment = caller.role == "recovery"
            || (caller.role == "auditor" && path == "/v1alpha1/events")
            || (caller.role == "operator"
                && (path.ends_with("/cancel") || path == "/v1alpha1/external/revoke"))
            || (purpose == Purpose::Internal && path.ends_with("/receipts"));
        if matches!(purpose, Purpose::Management | Purpose::Internal)
            && !preflight
            && !containment
            && !self.directory.enabled(&caller)
        {
            return Ok(forbidden());
        }
        if purpose == Purpose::Management {
            if [
                "caller",
                "tenant",
                "role",
                "subject",
                "reviewer",
                "fresh",
                "initiator",
            ]
            .iter()
            .any(|field| body.get(field).is_some())
            {
                return Ok(forbidden());
            }
            if caller.role == "requester"
                && path == "/v1alpha1/actors/support/changes"
                && !matches!(body["change"].as_str(), Some("invokeMandate" | "oversight"))
            {
                return Ok(forbidden());
            }
            if path.ends_with("/decisions") {
                let permitted = match body["decision"].as_str() {
                    Some("approve" | "refuse" | "sponsor" | "resolveOversight") => {
                        caller.role == "reviewer" && caller.fresh
                    }
                    Some("confirm") => caller.role == "owner" && caller.fresh,
                    Some("answer") => matches!(caller.role.as_str(), "requester" | "reviewer"),
                    _ => false,
                };
                if !permitted {
                    return Ok(forbidden());
                }
            }
        }
        let (status, mut result) = match &self.handler {
            Endpoint::Local(_)
                if path == "/v1alpha1/external" || path.starts_with("/v1alpha1/external/") =>
            {
                return Ok(forbidden());
            }
            Endpoint::Local(handler) => handler(caller, method, path, body)?,
            Endpoint::Site(_)
                if purpose == Purpose::Management
                    && caller.role == "recovery"
                    && path.ends_with("/close")
                    && self.execution.is_some() =>
            {
                let execution = self.execution.as_ref().expect("execution checked");
                tokio::runtime::Handle::current().block_on(execution.recover(caller, path, body))
            }
            Endpoint::Site(site) => site.handle_authenticated(
                caller,
                method,
                path,
                body,
                peer.proof.as_deref(),
                Some(&self.directory),
            )?,
        };
        let status = StatusCode::from_u16(status)?;
        if status.is_client_error() || status.is_server_error() {
            if !result.is_object() {
                return Ok(unavailable());
            }
            if result.get("reason").is_none() {
                result["reason"] = json!("refused");
            }
            if result.get("correlationId").is_none() {
                result["correlationId"] = json!(super::correlation_id());
            }
        } else if !status.is_success() {
            return Ok(unavailable());
        }
        Ok((status, result))
    }
}

#[test]
fn execution_interfaces_are_separate_and_exclusive() {
    let roles = [
        "gateway",
        "connector",
        "runner",
        "owner",
        "service",
        "operator",
        "recovery",
        "human",
        "requester",
        "reviewer",
    ];
    for (method, path, expected) in [
        ("GET", "assignments", "runner"),
        ("POST", "attempts/a1/observations", "runner"),
        ("POST", "attempts/a1/readiness", "gateway"),
        ("POST", "operations", "connector"),
        ("POST", "operations/op1/claim", "connector"),
        ("POST", "operations/op1/receipts", "connector"),
    ] {
        let path = format!("/v1alpha1/{path}");
        for role in roles {
            let caller = Caller {
                role: role.into(),
                tenant: "t".into(),
                subject: "s".into(),
                fresh: true,
            };
            assert_eq!(
                allowed(Purpose::Internal, &caller, method, &path),
                role == expected,
                "{role} {path}"
            );
            if role == expected {
                assert!(!allowed(Purpose::Management, &caller, method, &path));
            }
        }
    }
}

#[test]
fn verifier_has_no_runner_mutations_or_management_access() {
    let mut c = Caller {
        role: "verifier".into(),
        subject: "service/verifier".into(),
        tenant: "t".into(),
        fresh: false,
    };
    for purpose in [
        Purpose::Internal,
        Purpose::Management,
        Purpose::Connector,
        Purpose::Inventory,
    ] {
        for (method, route) in [
            ("GET", "assignments"),
            ("POST", "attempts/a/observations"),
            ("POST", "operations"),
            ("POST", "operations/a/claim"),
            ("GET", "integrations"),
            ("GET", "events"),
            ("POST", "attempts/a/readiness"),
        ] {
            assert_eq!(
                allowed(purpose, &c, method, &format!("/v1alpha1/{route}")),
                purpose == Purpose::Internal && route == "assignments"
            );
        }
    }
    c.subject = "unassigned".into();
    assert!(!allowed(
        Purpose::Internal,
        &c,
        "GET",
        "/v1alpha1/assignments"
    ));
}
