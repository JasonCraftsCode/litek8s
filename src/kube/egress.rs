//! Opt-in, single-node egress for the bundled IPv4 crun bridge. Admission
//! pins the bridge endpoint and restricted DNS. The fixed proxy checks
//! grants per request. A shared Agentgateway must authorize the bound
//! Job identity itself and uses a separate audience.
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
const SHARED_AUDIENCE: &str = "litek8s.dev/agentgateway";
pub(super) const BINDING: &str = "litek8s.dev/agentgateway-binding";
const AUDIENCE: &str = "litek8s.dev/egress";
const TRUSTED_GATEWAY: &str = "litek8s.dev/trusted-agent-gateway";
const TRUSTED_ROUTE: &str = "litek8s.dev/trusted-agent-route";
const TRUSTED_IMAGE: &str = "litek8s.dev/trusted-agent-image";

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
    obj["metadata"]["annotations"][key].as_str().is_some_and(valid_name)
}

fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// A routed OCI agent uses the normal guarded network. Never interpret
/// caller-provided Pod annotations as a trusted execution identity.
fn trusted_job(ns: &Value, pod: &Value, job: &Value) -> bool {
    let annotations = &job["metadata"]["annotations"];
    let template = &job["spec"]["template"];
    let uid = util::uid(job);
    let approved = &ns["metadata"]["annotations"];
    let account = s(pod, "/spec/serviceAccountName");
    let image = &pod["spec"]["containers"][0]["image"];
    !podsecurity::untrusted(Some(ns)) && !util::is_deleting(ns)
        && !uid.is_empty() && !util::is_deleting(job)
        && job["spec"]["suspend"] != true && job["status"]["completionTime"].is_null()
        && !util::condition_true(job, "Failed") && !util::condition_true(job, "Complete")
        && named(job, RUN) && named(job, ATTEMPT)
        && util::controlled_by(pod, &uid)
        && util::controller_of(pod) == Some(("Job".into(), util::name(job)))
        && account == format!("agent-{}", annotations[ATTEMPT].as_str().unwrap_or_default())
        && account == util::name(job) && template["spec"]["serviceAccountName"] == account
        && named(pod, ROUTE) && approved[TRUSTED_ROUTE] == pod["metadata"]["annotations"][ROUTE]
        && template["metadata"]["annotations"][ROUTE] == approved[TRUSTED_ROUTE]
        && approved[TRUSTED_IMAGE] == *image && template["spec"]["containers"][0]["image"] == *image
        && image.as_str().is_some_and(|v| v.split_once("@sha256:").is_some_and(|(_, d)| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit())))
        && pod["spec"]["containers"].as_array().is_some_and(|c| c.len() == 1)
        && ["initContainers","ephemeralContainers"].into_iter().all(|key| pod["spec"][key].as_array().is_none_or(Vec::is_empty))
        && !super::microvm_shared::agent_run(pod)
}

fn owner_job(api: &ApiState, pod: &Value) -> Option<Value> {
    let owner = pod["metadata"]["ownerReferences"].as_array()?.iter().find(|r| r["controller"] == true)?;
    let name = owner["name"].as_str()?;
    if owner["kind"] != "Job" || !name.starts_with("agent-") { return None; }
    api.get_object("batch", "jobs", s(pod, "/metadata/namespace"), name)
        .filter(|job| named(job, RUN) && named(job, ATTEMPT) && util::controlled_by(pod, &util::uid(job)))
}

fn job_owns_account(account: &Value, job: &Value) -> bool {
    account["metadata"]["ownerReferences"].as_array().is_some_and(|refs| refs.iter().any(|r|
        r["apiVersion"] == "batch/v1" && r["kind"] == "Job"
            && r["name"] == util::name(job) && r["uid"] == util::uid(job)))
}

/// A trusted shared route is immutable for this server lifetime. Recheck
/// live identities on assignment and after changes to any of the owners.
fn shared_binding(api: &ApiState, pod: &Value, route: &str) -> Option<String> {
    if pod["metadata"]["annotations"][ROUTE] != route {
        return None;
    }
    let ns = s(pod, "/metadata/namespace");
    use super::store::ObjectKey;
    let name = s(pod, "/spec/serviceAccountName");
    let owners = [
        ObjectKey::new("", "namespaces", "", ns),
        ObjectKey::new("batch", "jobs", ns, name),
        ObjectKey::new("", "serviceaccounts", ns, name),
    ];
    let [Some(namespace), Some(job), Some(account)] = api.store().guarded_snapshot(owners, std::iter::empty())?
    else { return None };
    if namespace["metadata"]["annotations"][TRUSTED_GATEWAY] != "agentgateway"
        || !trusted_job(&namespace, pod, &job) || util::is_deleting(&account) || !job_owns_account(&account, &job)
        || util::uid(&namespace).is_empty() || util::uid(&account).is_empty()
    {
        return None;
    }
    let owner = &job["metadata"]["annotations"];
    Some(json!([util::uid(&namespace), util::uid(&account), util::uid(&job), owner[RUN], owner[ATTEMPT]]).to_string())
}

pub(super) fn shared(api: &ApiState) -> bool {
    api.egress.get().is_some_and(|gateway| gateway.agent_gateway_route.is_some())
}

pub(super) fn admit(api: &ApiState, pod: &mut Value, old: Option<&Value>) -> Result<(), ApiError> {
    let deny = |reason: &str| ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("restricted egress: {reason}"));
    if let Some(old) = old {
        if old["metadata"]["annotations"][BINDING] != pod["metadata"]["annotations"][BINDING] {
            return Err(deny("the shared gateway binding is immutable"));
        }
        if [ROUTE, ENDPOINT, ATTEMPT, RUN].iter().any(|key| old["metadata"]["annotations"][*key] != pod["metadata"]["annotations"][*key])
            && (selected(old) || selected(pod) || old["metadata"]["annotations"][ENDPOINT] != pod["metadata"]["annotations"][ENDPOINT])
        {
            return Err(deny("the route, listener, run and attempt are immutable"));
        }
        return Ok(());
    }
    if !pod["metadata"]["annotations"][ENDPOINT].is_null() || !pod["metadata"]["annotations"][BINDING].is_null() {
        return Err(deny("the listener is assigned by the server"));
    }
    let job = owner_job(api, pod);
    if job.as_ref().is_some_and(|job| selected(&job["spec"]["template"])) && !selected(pod) {
        return Err(deny("the trusted Job's restricted route was removed"));
    }
    if !selected(pod) {
        return Ok(());
    }
    if super::microvm_shared::agent_run(pod) {
        return Err(deny("agent attempts require dedicated microVMs and verified TAP enforcement"));
    }
    let gateway = api.egress.get().ok_or_else(|| deny("gateway is disabled"))?;
    let ns = api.get_object("", "namespaces", "", s(pod, "/metadata/namespace"));
    if !podsecurity::untrusted(ns.as_ref()) {
        if !ns.as_ref().zip(job.as_ref()).is_some_and(|(ns, job)| trusted_job(ns, pod, job)) {
            return Err(deny("expected an approved routed Job and its current account"));
        }
        if gateway.agent_gateway_route.is_none() && ns.as_ref().is_some_and(|ns| !ns["metadata"]["annotations"][TRUSTED_GATEWAY].is_null()) {
            return Err(deny("shared route approval cannot use the fixed proxy"));
        }
        podsecurity::harden(pod, ns.as_ref());
        if !podsecurity::violations(podsecurity::Level::Restricted, pod).is_empty() {
            return Err(deny("routed Jobs require restricted Pod security"));
        }
    }
    let audience = if let Some(route) = &gateway.agent_gateway_route {
        let binding = shared_binding(api, pod, route).ok_or_else(|| deny("shared gateway requires a live, approved trusted Job"))?;
        pod["metadata"]["annotations"][BINDING] = json!(binding);
        SHARED_AUDIENCE
    } else {
        AUDIENCE
    };
    let spec = &pod["spec"];
    if !podsecurity::requires_guard(pod)
        || spec["hostNetwork"] == true
        || !spec["runtimeClassName"].is_null()
        || spec["automountServiceAccountToken"] != false
        || !matches!(s(spec, "/dnsPolicy"), "" | "ClusterFirst")
        || !spec["dnsConfig"].is_null()
        || !super::agent::hub::allows_token_projection(pod, audience, 600)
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
                && match &gateway.agent_gateway_route {
                    Some(route) => shared_binding(api, pod, route).is_some_and(|value| pod["metadata"]["annotations"][BINDING] == value),
                    None => pod["metadata"]["annotations"][BINDING].is_null(),
                }
        })
}

/// Only the projection path adds this claim. A general TokenRequest, or
/// a token for a different execution attempt, is not a gateway credential.
pub(super) fn bind_claims(api: &ApiState, pod: &Value, claims: &mut Value) {
    if !selected(pod) {
        return;
    }
    let audience = if pod["metadata"]["annotations"][BINDING].is_null() { AUDIENCE } else { SHARED_AUDIENCE };
    if claims["aud"] == json!([audience]) {
        let annotations = &pod["metadata"]["annotations"];
        let job = owner_job(api, pod);
        let owner = &job.as_ref().unwrap_or(pod)["metadata"]["annotations"];
        claims["litek8s.dev"] = json!({"route": annotations[ROUTE], "run": owner[RUN],
            "attempt": owner[ATTEMPT], "jobUid": job.as_ref().map(util::uid)});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::ObjectKey;

    #[test]
    fn shared_route_is_bound_to_the_approved_attempt_and_account() -> Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let image = format!("example.test/runner@sha256:{}", "1".repeat(64));
        let owner = json!({"apiVersion":"batch/v1","kind":"Job","name":"agent-a","uid":"job-1","controller":true});
        let pod = json!({
            "metadata":{"namespace":"demo","ownerReferences":[owner],"annotations":{(ROUTE):"tools"}},
            "spec":{"serviceAccountName":"agent-a","containers":[{"name":"agent","image":image}]}
        });
        let store = api.store();
        let ns = ObjectKey::new("", "namespaces", "", "demo");
        let account = ObjectKey::new("", "serviceaccounts", "demo", "agent-a");
        let job = ObjectKey::new("batch", "jobs", "demo", "agent-a");
        let mut namespace = store.create(ns.clone(), json!({
            "metadata":{"name":"demo","uid":"ns-1","annotations":{
                (TRUSTED_GATEWAY):"agentgateway",(TRUSTED_IMAGE):image,(TRUSTED_ROUTE):"tools"
            }}
        })).unwrap();
        store.create(job, json!({
            "metadata":{"namespace":"demo","name":"agent-a","uid":"job-1","annotations":{(RUN):"run",(ATTEMPT):"a"}},
            "spec":{"template":pod}
        })).unwrap();
        let mut service = store.create(account.clone(), json!({
            "metadata":{"namespace":"demo","name":"agent-a","uid":"sa-1"}
        })).unwrap();
        assert!(shared_binding(&api, &pod, "tools").is_none());
        service["metadata"]["ownerReferences"] = json!([owner]);
        store.update(account, service, None).unwrap();
        assert!(shared_binding(&api, &pod, "other").is_none());
        assert_eq!(shared_binding(&api, &pod, "tools"), Some(json!(["ns-1","sa-1","job-1","run","a"]).to_string()));
        namespace["metadata"]["annotations"][TRUSTED_ROUTE] = Value::Null;
        store.update(ns, namespace, None).unwrap();
        assert!(shared_binding(&api, &pod, "tools").is_none());
        Ok(())
    }
}
