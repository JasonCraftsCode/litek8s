//! Opt-in, single-node egress for the bundled IPv4 crun bridge. Admission
//! pins the two listeners. Authority to use a route is separate and is
//! checked against the live assignment on every request.
use std::net::{IpAddr, SocketAddrV4};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use hyper::StatusCode;
use serde_json::{Value, json};

use super::{
    controllers::util::{self, s},
    podsecurity, rbac,
    server::{ApiError, ApiState},
};

mod gateway;
pub(super) use gateway::Gateway;

pub(super) const FEATURE: &str = "restricted-egress-v1";
pub(super) const ROUTE: &str = "litek8s.dev/egress-route";
pub(super) const ENDPOINT: &str = "litek8s.dev/egress-endpoint";
pub(super) const DNS_PORT: u16 = 1053;
const RUN: &str = "litek8s.dev/run-id";
const ATTEMPT: &str = "litek8s.dev/attempt-id";
const AUDIENCE: &str = "litek8s.dev/egress";

pub(super) fn selected(pod: &Value) -> bool {
    !pod["metadata"]["annotations"][ROUTE].is_null()
}

pub(super) fn endpoint(pod: &Value) -> Option<SocketAddrV4> {
    pod["metadata"]["annotations"][ENDPOINT].as_str()?.parse().ok()
}

pub(super) async fn start(api: &Arc<ApiState>, bridge: Option<IpAddr>, node: &str) -> Result<()> {
    let Some(path) = std::env::var_os("LITEK8S_EGRESS_CONFIG") else { return Ok(()) };
    ensure!(
        api.authz.mode == rbac::Mode::Rbac
            && !api.network_dual_stack()
            && api.ha().is_none()
            && api.node_integrations.network_profile() == super::agent::DEFAULT_NETWORK_PROFILE
            && api.node_integrations.service_dataplane.is_builtin()
            && api.integrations().pod_routes_owner.is_bundled(),
        "restricted egress requires RBAC and a single server with the bundled IPv4 network"
    );
    let gateway = Gateway::load(path.into(), node.to_owned())?;
    ensure!(bridge == Some(IpAddr::V4(*gateway.listen.ip())), "egress listener must use this node's bridge address");
    gateway.start(api).await
}

fn named(obj: &Value, key: &str) -> bool {
    obj["metadata"]["annotations"][key]
        .as_str()
        .is_some_and(|value| !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

pub(super) fn admit(api: &ApiState, pod: &mut Value, old: Option<&Value>) -> Result<(), ApiError> {
    let deny = |reason: &str| ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("restricted egress: {reason}"));
    if let Some(old) = old {
        if [ROUTE, ENDPOINT, ATTEMPT, RUN].iter().any(|key| old["metadata"]["annotations"][*key] != pod["metadata"]["annotations"][*key])
            && (selected(old) || selected(pod) || old["metadata"]["annotations"][ENDPOINT] != pod["metadata"]["annotations"][ENDPOINT])
        {
            return Err(deny("the route, listener, run and attempt are immutable"));
        }
        return Ok(());
    }
    if !pod["metadata"]["annotations"][ENDPOINT].is_null() {
        return Err(deny("the listener is assigned by the server"));
    }
    if !selected(pod) {
        return Ok(());
    }
    if super::microvm_shared::agent_run(pod) {
        return Err(deny("agent attempts require dedicated microVMs and verified TAP enforcement"));
    }
    let gateway = api.egress.get().ok_or_else(|| deny("gateway is disabled"))?;
    let spec = &pod["spec"];
    let ns = api.get_object("", "namespaces", "", s(pod, "/metadata/namespace"));
    if !podsecurity::requires_guard(pod)
        || !podsecurity::untrusted(ns.as_ref())
        || spec["hostNetwork"] == true
        || !spec["runtimeClassName"].is_null()
        || spec["automountServiceAccountToken"] != false
        || !matches!(s(spec, "/dnsPolicy"), "" | "ClusterFirst")
        || !spec["dnsConfig"].is_null()
        || !super::agent::hub::allows_token_projection(pod, AUDIENCE, 600)
        || super::agent::hub::projections(pod, "serviceAccountToken").count() != 1
    {
        return Err(deny("requires a guarded crun Pod, ClusterFirst DNS and a 600 second egress token projection only"));
    }
    if !named(pod, ROUTE) {
        return Err(deny("invalid route"));
    }
    let hostname = "kubernetes.io/hostname";
    if !s(spec, "/nodeName").is_empty() && spec["nodeName"] != gateway.node
        || !spec["nodeSelector"][hostname].is_null() && spec["nodeSelector"][hostname] != gateway.node
        || !spec["nodeSelector"].is_null() && !spec["nodeSelector"].is_object()
    {
        return Err(deny("the gateway is local to the control-plane node"));
    }
    pod["spec"]["nodeSelector"][hostname] = json!(gateway.node);
    pod["metadata"]["annotations"][ENDPOINT] = json!(gateway.listen.to_string());
    Ok(())
}

pub(super) fn can_dispatch(api: &ApiState, pod: &Value, node: &str) -> bool {
    !selected(pod)
        || api.egress.get().is_some_and(|gateway| {
            gateway.node == node
                && !super::microvm_shared::agent_run(pod)
                && endpoint(pod) == Some(gateway.listen)
                && podsecurity::requires_guard(pod)
                && pod["spec"]["runtimeClassName"].is_null()
                && api.hub.nodes_with_feature(FEATURE).iter().any(|n| n == node)
        })
}

/// Only the projection path adds this claim. A general TokenRequest, or
/// a token for a different execution attempt, is not a gateway credential.
pub(super) fn bind_claims(pod: &Value, claims: &mut Value) {
    if selected(pod) && claims["aud"] == json!([AUDIENCE]) {
        let annotations = &pod["metadata"]["annotations"];
        claims["litek8s.dev"] = json!({"route": annotations[ROUTE], "run": annotations[RUN], "attempt": annotations[ATTEMPT]});
    }
}
