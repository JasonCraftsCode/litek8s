//! API aggregation, as kube-aggregator does it: an APIService with a
//! `spec.service` hands its group version to an extension API server running
//! in the cluster. A loop checks each one like the aggregator's availability
//! controller (the `Available` condition) and lists the resources it serves
//! in discovery; requests under `/apis/<group>/<version>/` are proxied to the
//! Service over TLS.
//!
//! Verified extension API servers receive the authenticated user through
//! the API server's dedicated front-proxy certificate.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
#[cfg(test)]
use base64::Engine;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{CONNECTION, HOST, TRANSFER_ENCODING, UPGRADE};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::admission;
use super::apf::Seat;
use super::controllers::util;
use super::rbac::{self, UserInfo};
use super::registry::ResourceType;
use super::server::{ApiError, ApiState, Body, Req};
use crate::obs::resource_metrics;

pub(crate) const CUSTOM_METRICS: &str = "custom.metrics.k8s.io";
pub(crate) const EXTERNAL_METRICS: &str = "external.metrics.k8s.io";

pub(crate) fn is_metric_group(group: &str) -> bool {
    matches!(group, CUSTOM_METRICS | EXTERNAL_METRICS)
}

const GROUP: &str = "apiregistration.k8s.io";
const PLURAL: &str = "apiservices";
/// Upper bound for one APIService's availability check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// The APIService that delegates `group/version` to a Service, if any.
pub(crate) fn service_for(state: &ApiState, group: &str, version: &str) -> Option<Value> {
    if group.is_empty() {
        return None;
    }
    let api = state.get_object(GROUP, PLURAL, "", &format!("{version}.{group}"))?;
    delegates(&api).then_some(api)
}

fn delegates(api: &Value) -> bool {
    !util::s(api, "/spec/service/name").is_empty()
}

fn version_priority(api: &Value) -> i64 {
    api["spec"]["versionPriority"].as_i64().unwrap_or_default()
}

fn kube_version(version: &str) -> Option<(u8, u64, u64)> {
    let version = version.strip_prefix('v')?;
    let (major, phase, minor) = if let Some((major, minor)) = version.split_once("beta") {
        (major, 1, minor.parse().ok()?)
    } else if let Some((major, minor)) = version.split_once("alpha") {
        (major, 0, minor.parse().ok()?)
    } else {
        (version, 2, 0)
    };
    Some((phase, major.parse().ok()?, minor))
}

/// APIService versionPriority takes precedence over the Kubernetes version order.
pub(super) fn metric_versions(state: &ApiState, group: &str) -> Vec<String> {
    let (services, _) = state.store().list(GROUP, PLURAL, None);
    let mut versions: Vec<_> = services
        .iter()
        .filter(|api| util::s(api, "/spec/group") == group && delegates(api))
        .map(|api| (util::s(api, "/spec/version"), version_priority(api)))
        .collect();
    versions.sort_by_key(|&(version, priority)| {
        (Reverse(priority), Reverse(kube_version(version)), version)
    });
    versions.into_iter().map(|(version, _)| version.into()).collect()
}

/// Choose among the versions the client understands, including during an outage.
pub(crate) fn preferred_metric_service(
    state: &ApiState,
    group: &str,
    supported: &[&'static str],
) -> Option<(&'static str, Value)> {
    supported
        .iter()
        .filter_map(|&version| service_for(state, group, version).map(|api| (version, api)))
        .max_by_key(|(version, api)| (version_priority(api), kube_version(version)))
}

/// Open an HTTP connection and prepare the request for the extension server.
async fn connect(
    state: &ApiState,
    api: &Value,
    mut request: Request<Full<Bytes>>,
    user: Option<&UserInfo>,
) -> Result<(
    Request<Full<Bytes>>,
    SendRequest<Full<Bytes>>,
    impl Future<Output = hyper::Result<()>> + Send + use<>,
)> {
    let ns = util::s(api, "/spec/service/namespace");
    let name = util::s(api, "/spec/service/name");
    let port = api
        .pointer("/spec/service/port")
        .and_then(Value::as_i64)
        .unwrap_or(443);
    let backend = admission::resolve_service(state, ns, name, port)?;
    let ca = admission::ca_bundle(&api["spec"])?;
    let insecure = api
        .pointer("/spec/insecureSkipTLSVerify")
        .and_then(Value::as_bool)
        == Some(true);
    let server_name = format!("{name}.{ns}.svc");
    let identity = user
        .map(|_| {
            state
                .tls()
                .context("API aggregation front-proxy identity is unavailable")
        })
        .transpose()?
        .map(|tls| tls.metrics_proxy_identity());
    let io =
        admission::tls_dial_with_identity(state, &backend, &server_name, ca, insecure, identity)
            .await?;
    let (sender, conn) = http1::handshake(TokioIo::new(io)).await?;
    let headers = request.headers_mut();
    headers.insert(HOST, server_name.parse()?);
    if let Some(user) = user {
        headers.insert("x-remote-user", user.username.parse()?);
        for group in &user.groups {
            headers.append("x-remote-group", group.parse()?);
        }
        for (key, values) in &user.extra {
            let key =
                percent_encoding::utf8_percent_encode(key, percent_encoding::NON_ALPHANUMERIC)
                    .to_string();
            let header =
                hyper::header::HeaderName::from_bytes(format!("x-remote-extra-{key}").as_bytes())?;
            for value in values {
                headers.append(header.clone(), value.parse()?);
            }
        }
    }
    Ok((request, sender, conn))
}

async fn send(
    state: &ApiState,
    api: &Value,
    request: Request<Full<Bytes>>,
    user: Option<&UserInfo>,
) -> Result<Response<Incoming>> {
    let (request, mut sender, conn) = connect(state, api, request, user).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender.send_request(request).await?)
}

/// Proxy a request for an aggregated group version. The response streams,
/// so watches work.
pub(crate) async fn proxy(state: &Arc<ApiState>, api: &Value, path: &str, req: &Req, seat: Option<Seat>) -> Result<Response<Body>, ApiError> {
    let unavailable = |e: anyhow::Error| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ServiceUnavailable",
            format!("the server is currently unable to handle the request: {e:#}"),
        )
    };
    // Like the aggregator: nothing reaches the extension server before the
    // availability check passed (which also put it in discovery).
    let available = util::conditions_of(api)
        .iter()
        .any(|c| util::s(c, "/type") == "Available" && util::s(c, "/status") == "True");
    if !available {
        return Err(unavailable(anyhow::anyhow!("service unavailable")));
    }
    let uri = if req.raw_query().is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", req.raw_query())
    };
    let mut builder = Request::builder().method(req.method().clone()).uri(uri);
    for (k, v) in req.headers() {
        if k == HOST
            || k == CONNECTION
            || k == UPGRADE
            || k == TRANSFER_ENCODING
            || k.as_str() == "authorization"
            || k.as_str().starts_with("x-remote-")
            || k.as_str().starts_with("impersonate-")
            || k.as_str() == super::authn::FORWARDED_AUTH_HEADER
            || k.as_str() == super::authn::FORWARDED_USER_HEADER
            || k.as_str() == super::join::NODE_HEADER
            || k.as_str() == super::join::PASSWORD_HEADER
        {
            continue;
        }
        builder = builder.header(k, v);
    }
    let request = builder.body(Full::new(req.body().clone())).map_err(|e| unavailable(e.into()))?;
    let user = proxy_user(state, api, req.user.as_ref());
    let deadline = req.deadline();
    let connection_limit = Instant::now() + Duration::from_secs(30);
    let request_limit = deadline.filter(|limit| *limit <= connection_limit);
    let response = tokio::time::timeout_at(request_limit.unwrap_or(connection_limit), send(state, api, request, user))
        .await
        .map_err(|_| {
            if request_limit.is_some() {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "request deadline expired reaching the extension API server")
            } else {
                unavailable(anyhow::anyhow!("timed out reaching the extension API server"))
            }
        })?
        .map_err(unavailable)?;
    let (parts, body) = response.into_parts();
    let body = body.map_err(std::io::Error::other).boxed_unsync();
    let mut resp = Response::new(match deadline {
        Some(deadline) => metered_response_body(body, seat, deadline),
        None => body,
    });
    *resp.status_mut() = parts.status;
    for (k, v) in &parts.headers {
        if k == CONNECTION || k == TRANSFER_ENCODING || k.as_str() == "keep-alive" {
            continue;
        }
        resp.headers_mut().append(k, v.clone());
    }
    Ok(resp)
}

// Backpressure limits buffering to one frame. Read and transmit under the
// same deadline so a stalled backend or client cannot hold the seat forever.
fn metered_response_body(mut body: Body, seat: Option<Seat>, deadline: Instant) -> Body {
    let (send, receive) = mpsc::channel(1);
    let (terminal, result) = oneshot::channel();
    tokio::spawn(async move {
        let _seat = seat;
        let forward = async {
            while let Some(frame) = body.frame().await {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => return Some(error),
                };
                if send.send(Ok(frame)).await.is_err() { break; }
            }
            None
        };
        let error = tokio::select! {
            _ = send.closed() => None,
            error = forward => error,
            _ = tokio::time::sleep_until(deadline) => Some(std::io::Error::new(std::io::ErrorKind::TimedOut, "extension API response timed out")),
        };
        if let Some(error) = error {
            let _ = terminal.send(error);
        }
    });
    let frames = futures_util::stream::unfold((receive, Some(result)), |(mut receive, result)| async {
        if let Some(frame) = receive.recv().await {
            return Some((frame, (receive, result)));
        }
        let error = result?.await.ok()?;
        Some((Err(error), (receive, None)))
    });
    StreamBody::new(frames).boxed_unsync()
}

fn proxy_user<'a>(
    state: &ApiState,
    api: &Value,
    user: Option<&'a UserInfo>,
) -> Option<&'a UserInfo> {
    if api["spec"]["insecureSkipTLSVerify"] != true && state.tls().is_some() {
        user
    } else {
        None
    }
}

pub(super) enum SchemaSource {
    Local,
    Extension(Value),
    Missing,
}

/// Never let an APIService shadow a locally defined schema. Local resource
/// metrics use the aggregated registry too, without remote discovery data.
pub(super) fn schema_source(state: &ApiState, group: &str, version: &str) -> SchemaSource {
    use super::cel::lib::{is_dns1123_label, is_dns1123_subdomain};

    let resources = state.registry.resources(group, version);
    if resources.iter().any(|r| !r.aggregated || r.legacy_discovery.is_none()) {
        return SchemaSource::Local;
    }
    if !resources.is_empty()
        && is_dns1123_subdomain(group).is_empty()
        && is_dns1123_label(version).is_empty()
        && let Some(api) = service_for(state, group, version)
        && api["spec"]["group"] == group
        && api["spec"]["version"] == version
        && !util::is_deleting(&api)
        && util::condition_true(&api, "Available")
    {
        return SchemaSource::Extension(api);
    }
    SchemaSource::Missing
}

/// Fetch only the canonical schema for the registered group. Do not forward
/// caller headers, follow redirects or trust a backend-provided URL or hash.
pub(super) async fn extension_schema(
    state: &ApiState,
    api: &Value,
    req: &Req,
    group: &str,
    version: &str,
) -> Result<Bytes, ApiError> {
    #[derive(serde::Deserialize)]
    struct Document<'a> {
        openapi: &'a str,
        #[serde(borrow)]
        paths: &'a serde_json::value::RawValue,
    }
    let unavailable = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable",
        "aggregated OpenAPI v3 schema is unavailable");
    let request = Request::get(format!("/openapi/v3/apis/{group}/{version}"))
        .header(hyper::header::ACCEPT, "application/json")
        .header(CONNECTION, "close")
        .body(Full::new(Bytes::new())).map_err(|_| unavailable())?;
    let user = proxy_user(state, api, req.user.as_ref());
    let limit = Instant::now() + Duration::from_secs(5);
    let deadline = req.deadline().unwrap_or(limit).min(limit);
    let bytes = tokio::time::timeout_at(deadline, read_limited(state, api, request, user))
        .await.map_err(|_| unavailable())?.map_err(|_| unavailable())?;
    let doc: Document<'_> = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    if !doc.openapi.starts_with("3.") || !doc.paths.get().starts_with('{')
        || !matches!(schema_source(state, group, version), SchemaSource::Extension(current) if current == *api)
    {
        return Err(unavailable());
    }
    Ok(bytes)
}

pub(crate) async fn adapter_metrics(
    state: &Arc<ApiState>,
    api: &Value,
    path: &str,
    user: &UserInfo,
    deadline: tokio::time::Instant,
) -> Result<Vec<Value>> {
    // Queries queued behind the collection limit share the original deadline.
    if tokio::time::Instant::now() >= deadline {
        bail!("the metric adapter timed out");
    }
    let user = proxy_user(state, api, Some(user))
        .context("the metric adapter requires verified TLS for autoscaler authentication")?;
    let uri: hyper::Uri = path.parse()?;
    let query = super::server::parse_query(uri.query());
    let attributes = rbac::attributes_of("GET", uri.path(), &query);
    super::authn::authorize(state, user, &attributes)?;
    let request = Request::get(uri)
        .header(hyper::header::ACCEPT, "application/json")
        .header(CONNECTION, "close")
        .body(Full::new(Bytes::new()))?;
    tokio::time::timeout_at(deadline, async {
        let kind = if api["spec"]["group"] == EXTERNAL_METRICS {
            "ExternalMetricValueList"
        } else {
            "MetricValueList"
        };
        let bytes = read_limited(state, api, request, Some(user)).await?;
        let bytes = super::quantity_json::ADAPTER_METRICS.preserve(&bytes)?;
        let mut list: Value = serde_json::from_slice(&bytes)?;
        if list["kind"] != kind {
            bail!("expected {kind} from the metric adapter");
        }
        let Value::Array(items) = list["items"].take() else {
            bail!("missing metric items")
        };
        Ok(items)
    })
    .await
    .context("the metric adapter timed out")?
}

async fn read_limited(
    state: &ApiState,
    api: &Value,
    request: Request<Full<Bytes>>,
    user: Option<&UserInfo>,
) -> Result<Bytes> {
    let (request, mut sender, conn) = connect(state, api, request, user).await?;
    // Poll the driver with the response so dropping the collection also
    // closes the socket, including while an adapter stalls in the body.
    let response = async {
        let response = sender.send_request(request).await?;
        limited_response(response).await
    };
    tokio::pin!(response);
    tokio::select! {
        biased;
        result = &mut response => result,
        result = conn => {
            result?;
            response.await
        }
    }
}

async fn limited_response(response: Response<Incoming>) -> Result<Bytes> {
    let status = response.status();
    if !status.is_success() {
        bail!("the APIService returned {status}");
    }
    let bytes = Limited::new(response.into_body(), 8 * 1024 * 1024)
        .collect()
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))
        .context("reading APIService response")?
        .to_bytes();
    Ok(bytes)
}

/// The autoscaler's request uses delegated bearer authentication. Only
/// forward its token to a verified extension server.
pub(crate) async fn pod_metrics(
    state: &ApiState,
    api: &Value,
    namespace: &str,
    token: &str,
) -> Result<Vec<Value>> {
    if api
        .pointer("/spec/insecureSkipTLSVerify")
        .and_then(Value::as_bool)
        == Some(true)
    {
        bail!(
            "the resource metrics APIService requires verified TLS for autoscaler authentication"
        );
    }
    // The known PodMetrics endpoint uses our bearer identity. Its health
    // can differ from the general aggregator's anonymous discovery probe.
    let request = Request::get(format!(
        "/apis/{}/{}/namespaces/{namespace}/pods",
        resource_metrics::GROUP,
        resource_metrics::VERSION
    ))
    .header(hyper::header::ACCEPT, "application/json")
    .header(hyper::header::AUTHORIZATION, format!("Bearer {token}"))
    .header(CONNECTION, "close")
    .body(Full::new(Bytes::new()))?;
    tokio::time::timeout(Duration::from_secs(5), async {
        let bytes = read_limited(state, api, request, None).await?;
        let bytes = super::quantity_json::POD_METRICS.preserve(&bytes)?;
        let mut list: Value = serde_json::from_slice(&bytes)?;
        if list["kind"] != "PodMetricsList" {
            bail!("expected a PodMetricsList from the resource metrics APIService");
        }
        let Value::Array(items) = list["items"].take() else {
            bail!("PodMetricsList did not contain an items array")
        };
        Ok(items)
    })
    .await
    .context("the resource metrics APIService timed out")?
}

/// The resources an extension server lists for its group version.
async fn discover(
    state: &ApiState,
    api: &Value,
    group: &str,
    version: &str,
) -> Result<Vec<ResourceType>> {
    let request = Request::get(format!("/apis/{group}/{version}"))
        .header(hyper::header::ACCEPT, "application/json")
        .body(Full::new(Bytes::new()))?;
    // One deadline for the whole exchange, body included: a backend that
    // sends headers and then stalls must not hold the availability loop.
    let user = UserInfo {
        username: "system:kube-aggregator".into(),
        ..Default::default()
    }
    .authenticated();
    let user = proxy_user(state, api, Some(&user));
    let (status, bytes) = tokio::time::timeout(Duration::from_secs(5), async {
        let response = send(state, api, request, user).await?;
        let status = response.status();
        let bytes = response.into_body().collect().await?.to_bytes();
        anyhow::Ok((status, bytes))
    })
    .await
    .context("timed out")??;
    if !status.is_success() {
        bail!(
            "failing or missing response from https://{}/apis/{group}/{version}: bad status from {status}",
            util::s(api, "/spec/service/name")
        );
    }
    let list: Value = serde_json::from_slice(&bytes)?;
    if is_metric_group(group)
        && (list["kind"] != "APIResourceList"
            || list["groupVersion"] != format!("{group}/{version}")
            || !list
                .get("resources")
                .is_some_and(|resources| resources.is_array() || resources.is_null()))
    {
        bail!("expected an APIResourceList for {group}/{version}");
    }
    Ok(types_of(&list, group, version))
}

/// Resource types from an APIResourceList (subresources become flags).
fn types_of(list: &Value, group: &str, version: &str) -> Vec<ResourceType> {
    let all = list["resources"].as_array().map(Vec::as_slice).unwrap_or_default();
    let subresource = |name: &str, sub: &str| all.iter().any(|r| util::s(r, "/name") == format!("{name}/{sub}"));
    let strings = |r: &Value, key: &str| -> Vec<String> {
        r.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };
    all.iter()
        .map(|r| {
            let plural = util::s(r, "/name").to_string();
            let kind = util::s(r, "/kind").to_string();
            ResourceType {
                group: group.into(),
                version: version.into(),
                singular: match util::s(r, "/singularName") {
                    "" => kind.to_lowercase(),
                    s => s.to_string(),
                },
                namespaced: r.get("namespaced").and_then(Value::as_bool).unwrap_or(false),
                short_names: strings(r, "shortNames"),
                categories: strings(r, "categories"),
                has_status: subresource(&plural, "status"),
                has_scale: subresource(&plural, "scale"),
                printer_columns: Vec::new(),
                custom: false,
                aggregated: true,
                storage_version_hash: None,
                legacy_discovery: Some(r.clone()),
                kind,
                plural,
            }
        })
        .collect()
}

/// Set the `Available` condition (kept first, as the aggregator does).
fn set_available(state: &ApiState, api: &Value, ok: bool, reason: &str, message: &str) {
    // Every server discovers aggregated APIs; the leader writes status.
    if !state.leads() {
        return;
    }
    let mut conditions = util::conditions_of(api);
    let status = if ok { "True" } else { "False" };
    let now = util::rfc3339(util::now());
    match conditions.iter_mut().find(|c| util::s(c, "/type") == "Available") {
        Some(c) => {
            if util::s(c, "/status") != status {
                c["lastTransitionTime"] = json!(now);
            }
            c["status"] = json!(status);
            c["reason"] = json!(reason);
            c["message"] = json!(message);
        }
        None => conditions.insert(0, json!({"type": "Available", "status": status, "lastTransitionTime": now, "reason": reason, "message": message})),
    }
    let mut status = api.get("status").cloned().unwrap_or_else(|| json!({}));
    status["conditions"] = json!(conditions);
    let _ = util::write_status(state, GROUP, PLURAL, api, status);
}

async fn check(state: &ApiState, api: &Value) -> Option<(String, String)> {
    let group = util::s(api, "/spec/group").to_string();
    let version = util::s(api, "/spec/version").to_string();
    if service_for(state, &group, &version).is_none() {
        set_available(state, api, true, "Local", "Local APIServices are always available");
        return None;
    }
    let ns = util::s(api, "/spec/service/namespace");
    let name = util::s(api, "/spec/service/name");
    let (ok, reason, message) = if state.get_object("", "services", ns, name).is_none() {
        state.registry.update_aggregated(&group, &version, None);
        (
            false,
            "ServiceNotFound",
            format!("service/{name} in \"{ns}\" is not present"),
        )
    } else {
        let result = discover(state, api, &group, &version).await;
        if !current_registration(state, api) { return None; }
        match result {
            Ok(types) => {
                state.registry.set_aggregated(&group, &version, types);
                (true, "Passed", "all checks passed".to_string())
            }
            Err(e) => {
                state.registry.update_aggregated(&group, &version, None);
                let reason = if format!("{e:#}").contains("endpoints") {
                    "MissingEndpoints"
                } else {
                    "FailedDiscoveryCheck"
                };
                (false, reason, format!("{e:#}"))
            }
        }
    };
    // Re-read: the request may have taken a while.
    if let Some(current) = state.get_object(GROUP, PLURAL, "", &util::name(api)) {
        set_available(state, &current, ok, reason, &message);
    }
    Some((group, version))
}

/// What the API server serves itself for a group version no APIService
/// delegates: the resource metrics API from the observability store.
fn local_types(state: &ApiState, group: &str, version: &str) -> Option<Vec<ResourceType>> {
    (group == resource_metrics::GROUP
        && version == resource_metrics::VERSION
        && state.obs.get().is_some())
    .then(resource_metrics::types)
}

fn current_registration(state: &ApiState, api: &Value) -> bool {
    state.get_object(GROUP, PLURAL, "", &util::name(api)).is_some_and(|current|
        current["metadata"]["uid"] == api["metadata"]["uid"] && current["spec"] == api["spec"])
}

async fn availability(state: &ApiState, api: &Value) -> Option<(String, String)> {
    // One slow APIService must never stop the others from being checked.
    match tokio::time::timeout(CHECK_TIMEOUT, check(state, api)).await {
        Ok(result) => result,
        Err(_) => {
            if !current_registration(state, api) { return None; }
            let gv = (util::s(api, "/spec/group").to_string(), util::s(api, "/spec/version").to_string());
            state.registry.update_aggregated(&gv.0, &gv.1, None);
            if let Some(current) = state.get_object(GROUP, PLURAL, "", &util::name(api)) {
                set_available(state, &current, false, "FailedDiscoveryCheck", "availability check timed out");
            }
            Some(gv)
        }
    }
}

/// The availability loop.
pub async fn run(state: Arc<ApiState>) {
    use futures_util::StreamExt;
    let mut served: HashSet<(String, String)> = HashSet::new();
    let mut registrations = state.store().api_services.subscribe();
    let slots = tokio::sync::Semaphore::new(8);
    loop {
        let mut backends = state.store().api_backends.subscribe();
        crate::changes::AGGREGATION_LISTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (apis, _) = state.store().list(GROUP, PLURAL, None);
        *state.store().delegated_services.lock().unwrap() = apis
            .iter()
            .filter(|api| delegates(api))
            .map(|api| {
                (
                    util::s(api, "/spec/service/namespace").to_owned(),
                    util::s(api, "/spec/service/name").to_owned(),
                )
            })
            .collect();
        let now: HashSet<_> = apis
            .iter()
            .filter(|api| delegates(api))
            .map(|api| {
                (
                    util::s(api, "/spec/group").to_owned(),
                    util::s(api, "/spec/version").to_owned(),
                )
            })
            .collect();
        for (group, version) in served.difference(&now) {
            state
                .registry
                .update_aggregated(group, version, local_types(&state, group, version));
        }
        served = now;
        if served.is_empty() {
            drop(backends);
            for api in &apis {
                check(&state, api).await;
            }
            if registrations.changed().await.is_err() {
                return;
            }
            continue;
        }
        // Each delegate has its own health deadline. Rebuilding the set
        // drops outstanding probes, including ones waiting for a permit.
        let mut probes = apis
            .iter()
            .map(|api| async {
                loop {
                    let permit = slots.acquire().await.unwrap();
                    let probe = availability(&state, api);
                    match state.etcd_multi().and_then(|multi| multi.term()) {
                        Some(term) => super::etcd::multi::in_term(term, probe).await,
                        None => probe.await,
                    };
                    drop(permit);
                    if !delegates(api) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            })
            .collect::<futures_util::stream::FuturesUnordered<_>>();
        tokio::select! {
            biased;
            _ = registrations.changed() => {}
            _ = backends.changed() => {}
            _ = async { while probes.next().await.is_some() {} } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::body::Frame;

    #[test]
    fn invalidations_exclude_status_and_unrelated_backends() -> anyhow::Result<()> {
        use super::super::store::ObjectKey;
        let state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let store = state.store();
        let mut registrations = store.api_services.subscribe();
        let mut backends = store.api_backends.subscribe();
        let key = ObjectKey::new(GROUP, PLURAL, "", "v1.example");
        let mut obj = store
            .create(
                key.clone(),
                json!({"metadata":{"name":"v1.example"},"spec":{"service":{"name":"svc","namespace":"ns"}}}),
            )
            .unwrap();
        assert!(registrations.has_changed()?);
        registrations.borrow_and_update();
        obj["status"] = json!({"conditions":[]});
        let mut obj = store.update(key.clone(), obj, None).unwrap();
        assert!(!registrations.has_changed()?);
        obj["spec"]["service"]["port"] = json!(443);
        store.update(key, obj, None).unwrap();
        assert!(registrations.has_changed()?);
        store
            .delegated_services
            .lock()
            .unwrap()
            .insert(("ns".into(), "svc".into()));
        store
            .create(
                ObjectKey::new("", "services", "ns", "other"),
                json!({"metadata":{"name":"other"}}),
            )
            .unwrap();
        assert!(!backends.has_changed()?);
        let slice = ObjectKey::new("discovery.k8s.io", "endpointslices", "ns", "slice");
        let mut obj = store
            .create(
                slice.clone(),
                json!({"metadata":{"name":"slice","labels":{"kubernetes.io/service-name":"svc"}}}),
            )
            .unwrap();
        assert!(backends.has_changed()?);
        backends.borrow_and_update();
        obj["metadata"]["labels"] = json!({});
        store.update(slice, obj, None).unwrap();
        assert!(backends.has_changed()?);
        Ok(())
    }

    #[tokio::test]
    async fn apf_aggregated_response_releases_its_seat_on_finish_drop_and_deadline() -> anyhow::Result<()> {
        let state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let apf = crate::kube::apf::Apf::default();
        let executing = || {
            let mut metrics = String::new();
            apf.render(&mut metrics);
            metrics.lines().any(|line| line.starts_with("litek8s_apf_executing_requests{") && line.ends_with(" 1"))
        };
        let attrs = crate::kube::rbac::Attributes::non_resource("get", "/test");
        for finish in ["eof", "error", "drop", "timeout"] {
            let seat = apf.admit(state.store(), None, &attrs, None).await.1.unwrap().unwrap();
            let (upstream, mut receive) = mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(1);
            let body = StreamBody::new(futures_util::stream::poll_fn(move |cx| receive.poll_recv(cx))).boxed_unsync();
            let deadline = Instant::now() + if finish == "timeout" { Duration::from_millis(30) } else { Duration::from_secs(5) };
            let mut response = metered_response_body(body, Some(seat), deadline);
            assert!(executing());
            match finish {
                "eof" => {
                    upstream.send(Ok(Frame::data(Bytes::from_static(b"list")))).await?;
                    assert_eq!(response.frame().await.unwrap()?.into_data().unwrap(), "list");
                    assert!(executing(), "the response is still open upstream");
                    drop(upstream);
                    assert!(response.frame().await.is_none());
                }
                "drop" => drop(response),
                "error" => {
                    upstream.send(Ok(Frame::data(Bytes::from_static(b"first")))).await?;
                    upstream.send(Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "backend closed"))).await?;
                    tokio::time::timeout(Duration::from_secs(1), async {
                        while executing() { tokio::task::yield_now().await; }
                    }).await?;
                    assert_eq!(response.frame().await.unwrap()?.into_data().unwrap(), "first");
                    assert_eq!(response.frame().await.unwrap().unwrap_err().kind(), std::io::ErrorKind::ConnectionReset);
                }
                "timeout" => {
                    // A downstream reader need not poll the body for the seat to expire.
                    tokio::time::sleep_until(deadline).await;
                    tokio::time::timeout(Duration::from_secs(1), async {
                        while executing() {
                            tokio::task::yield_now().await;
                        }
                    }).await?;
                    assert_eq!(response.frame().await.unwrap().unwrap_err().kind(), std::io::ErrorKind::TimedOut);
                }
                _ => unreachable!(),
            }
            tokio::time::timeout(Duration::from_secs(1), async {
                while executing() {
                    tokio::task::yield_now().await;
                }
            }).await?;
        }
        Ok(())
    }

    #[test]
    fn custom_metrics_discovery_keeps_resource_metric_pairs() {
        let list = json!({"resources": [
            {"name":"pods/queue_depth","kind":"MetricValueList","namespaced":true,"verbs":["get"]},
            {"name":"services/queue_depth","kind":"MetricValueList","namespaced":true,"verbs":["get"]},
        ]});
        let state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let types = types_of(&list, CUSTOM_METRICS, "v1beta2");
        assert_eq!(types.len(), 2);
        state
            .registry
            .set_aggregated(CUSTOM_METRICS, "v1beta2", types);
        let legacy =
            super::super::discovery::resource_list(&state.registry, CUSTOM_METRICS, "v1beta2");
        assert_eq!(legacy["resources"], list["resources"]);

        let discovery = super::super::discovery::aggregated(&state, false);
        let group = discovery["items"].as_array().unwrap().iter()
            .find(|entry| entry["metadata"]["name"] == CUSTOM_METRICS).unwrap();
        let resources = group["versions"][0]["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 2);
        for (entry, parent) in resources.iter().zip(["pods", "services"]) {
            assert_eq!(entry["resource"], parent);
            assert_eq!(entry["responseKind"], json!({}));
            assert_eq!(entry["scope"], "Namespaced");
            assert!(entry["verbs"].is_null());
            let subresources = entry["subresources"].as_array().unwrap();
            assert_eq!(subresources.len(), 1);
            assert_eq!(subresources[0]["subresource"], "queue_depth");
            assert_eq!(subresources[0]["verbs"], json!(["get"]));
            assert_eq!(subresources[0]["responseKind"]["kind"], "MetricValueList");
        }
    }

    #[tokio::test]
    async fn openapi_v3_serves_current_extension_schema_and_withdraws_it() -> Result<()> {
        use hyper::service::service_fn;
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::net::{TcpListener, TcpStream};

        const GV: &str = "apis/wardle.example.com/v1beta1";
        const PATH: &str = "/openapi/v3/apis/wardle.example.com/v1beta1";
        let api = TcpListener::bind("127.0.0.1:0").await?;
        let addr = api.local_addr()?;
        let state = Arc::new(ApiState::open(None, addr.to_string(), false)?);
        let backend = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["sample.default.svc".into()])?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        )).with_safe_default_protocol_versions()?.with_no_client_auth().with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        state.create_object("", "services", Some("default"), json!({
            "metadata":{"name":"sample"}, "spec":{"ports":[{"port":443}]}
        }))?;
        state.create_object("", "endpoints", Some("default"), json!({
            "metadata":{"name":"sample"},
            "subsets":[{"addresses":[{"ip":"127.0.0.1"}],"ports":[{"port":backend.local_addr()?.port()}]}]
        }))?;
        let registration = state.create_object(GROUP, PLURAL, None, json!({
            "metadata":{"name":"v1beta1.wardle.example.com"},
            "spec":{"group":"wardle.example.com","version":"v1beta1",
                "groupPriorityMinimum":100,"versionPriority":100,
                "service":{"name":"sample","namespace":"default","port":443},
                "caBundle":base64::engine::general_purpose::STANDARD.encode(cert.cert.pem())}
        }))?;
        let registration_state = state.clone();
        let extension = tokio::spawn(async move {
            let accept = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            for (path, withdraw) in [("/apis/wardle.example.com/v1beta1", false), (PATH, false), (PATH, true)] {
                let io = accept.accept(backend.accept().await?.0).await?;
                if withdraw {
                    // The last request is in flight when the registration disappears.
                    registration_state.delete_named(GROUP, PLURAL, "", "v1beta1.wardle.example.com")?;
                }
                let service = service_fn(move |req: Request<Incoming>| async move {
                    assert_eq!(req.uri(), path);
                    assert!(!req.headers().contains_key("authorization"));
                    let body = if path == PATH {
                        json!({"openapi":"3.0.0","info":{"title":"sample","version":"v1beta1"},
                            "paths":{},"components":{"schemas":{"Flunder":{"type":"object"}}}})
                    } else {
                        json!({"kind":"APIResourceList","groupVersion":"wardle.example.com/v1beta1",
                            "resources":[{"name":"flunders","kind":"Flunder","namespaced":true}]})
                    };
                    Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from(body.to_string()))))
                });
                hyper::server::conn::http1::Builder::new().keep_alive(false)
                    .serve_connection(TokioIo::new(io), service).await?;
            }
            anyhow::Ok(())
        });
        let listener = tokio::spawn(super::super::server::serve_listener(state.clone(), api));
        let get = |path: &'static str| async move {
            let (mut sender, conn) = http1::handshake(TokioIo::new(TcpStream::connect(addr).await?)).await?;
            tokio::spawn(conn);
            let response = sender.send_request(Request::get(path).header(HOST, "localhost")
                .body(Full::new(Bytes::new()))?).await?;
            let status = response.status();
            let bytes = response.into_body().collect().await?.to_bytes();
            anyhow::Ok((status, serde_json::from_slice::<Value>(&bytes)?))
        };
        check(&state, &registration).await.unwrap();
        let (_, root) = get("/openapi/v3").await?;
        assert!(root["paths"][GV].is_object());
        assert!(root["paths"]["apis/apps/v1"]["serverRelativeURL"].as_str().unwrap().contains("?hash="));
        let (status, schema) = get("/openapi/v3/apis/wardle.example.com/v1beta1?hash=stale").await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(schema["components"]["schemas"]["Flunder"]["type"], "object");
        assert_eq!(root["paths"][GV]["serverRelativeURL"], PATH);
        assert_eq!(get(PATH).await?.0, StatusCode::SERVICE_UNAVAILABLE);
        extension.await??;
        // The availability loop has not yet removed its discovery entry.
        assert!(get("/openapi/v3").await?.1["paths"].get(GV).is_none());
        assert_eq!(get(PATH).await?.0, StatusCode::NOT_FOUND);
        listener.abort();
        Ok(())
    }

    #[tokio::test]
    async fn empty_adapter_discovery_is_current_until_the_check_fails() -> Result<()> {
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::{net::TcpListener, task::JoinSet};

        use super::super::discovery;

        let state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let backend = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["adapter.default.svc".into()])?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        state.create_object(
            "",
            "services",
            Some("default"),
            json!({
                "metadata": {"name": "adapter"}, "spec": {"ports": [{"port": 443}]}
            }),
        )?;
        state.create_object("", "endpoints", Some("default"), json!({
            "metadata": {"name": "adapter"},
            "subsets": [{"addresses": [{"ip": "127.0.0.1"}], "ports": [{"port": backend.local_addr()?.port()}]}]
        }))?;
        let register = |version: &str, priority| {
            state.create_object(GROUP, PLURAL, None, json!({
                "metadata": {"name": format!("{version}.{CUSTOM_METRICS}")},
                "spec": {"group": CUSTOM_METRICS, "version": version,
                    "groupPriorityMinimum": 100, "versionPriority": priority,
                    "service": {"name": "adapter", "namespace": "default", "port": 443},
                    "caBundle": base64::engine::general_purpose::STANDARD.encode(cert.cert.pem())}
            }))
        };
        let preferred = register("v1beta1", 200)?;
        let fallback = register("v1beta2", 100)?;
        let mut server = JoinSet::new();
        server.spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            for (version, status, resources) in [
                ("v1beta2", StatusCode::OK, json!([
                    {"name":"pods/queue_depth","kind":"MetricValueList","namespaced":true,"verbs":["get"]}
                ])),
                ("v1beta1", StatusCode::OK, json!([])),
                ("v1beta1", StatusCode::SERVICE_UNAVAILABLE, json!([])),
            ] {
                let io = acceptor.accept(backend.accept().await?.0).await?;
                let service = service_fn(move |request: Request<Incoming>| {
                    let resources = resources.clone();
                    async move {
                        assert_eq!(request.uri().path(), format!("/apis/{CUSTOM_METRICS}/{version}"));
                        let list = json!({
                            "kind": "APIResourceList",
                            "groupVersion": format!("{CUSTOM_METRICS}/{version}"),
                            "resources": resources,
                        });
                        let mut response = Response::new(Full::new(Bytes::from(list.to_string())));
                        *response.status_mut() = status;
                        response.headers_mut().insert(CONNECTION, "close".parse().unwrap());
                        Ok::<_, std::convert::Infallible>(response)
                    }
                });
                http1::Builder::new().serve_connection(TokioIo::new(io), service).await?;
            }
            anyhow::Ok(())
        });

        let versions = || {
            discovery::aggregated(&state, false)["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["metadata"]["name"] == CUSTOM_METRICS)
                .unwrap()["versions"]
                .clone()
        };
        check(&state, &fallback).await.unwrap();
        check(&state, &preferred).await.unwrap();
        let current = versions();
        assert_eq!(
            current[0],
            json!({"version": "v1beta1", "resources": [], "freshness": "Current"})
        );
        assert_eq!(current[1]["version"], "v1beta2");
        assert_eq!(current[1]["freshness"], "Current");
        assert_eq!(current[1]["resources"][0]["resource"], "pods");
        let service = service_for(&state, CUSTOM_METRICS, "v1beta1").unwrap();
        assert_eq!(service["status"]["conditions"][0]["status"], "True");
        assert_eq!(
            discovery::group(&state, CUSTOM_METRICS).unwrap()["preferredVersion"]["version"],
            "v1beta1"
        );
        assert_eq!(
            preferred_metric_service(&state, CUSTOM_METRICS, &["v1beta2", "v1beta1"])
                .unwrap()
                .0,
            "v1beta1"
        );

        check(&state, &preferred).await.unwrap();
        let after_failure = versions();
        assert_eq!(
            after_failure[0],
            json!({"version": "v1beta1", "resources": [], "freshness": "Stale"})
        );
        assert_eq!(after_failure[1], current[1]);
        let service = service_for(&state, CUSTOM_METRICS, "v1beta1").unwrap();
        assert_eq!(
            service["status"]["conditions"][0]["reason"],
            "FailedDiscoveryCheck"
        );
        server.join_next().await.unwrap()??;
        Ok(())
    }

    #[tokio::test]
    async fn metric_proxy_uses_separate_client_ca_and_forwards_authenticated_identity() -> Result<()> {
        assert_proxy_identity(CUSTOM_METRICS, "pods/queue_depth", "pods/*/queue_depth", false).await
    }

    #[tokio::test]
    async fn verified_extension_proxy_forwards_authenticated_identity() -> Result<()> {
        assert_proxy_identity("wardle.example.com", "flunders", "flunders", false).await
    }

    #[tokio::test]
    async fn insecure_extension_proxy_strips_credentials_and_identity() -> Result<()> {
        assert_proxy_identity("wardle.example.com", "flunders", "flunders", true).await
    }

    async fn assert_proxy_identity(group: &str, resource: &str, target: &str, insecure: bool) -> Result<()> {
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::{TcpListener, TcpStream},
        };

        let api_listener = TcpListener::bind("127.0.0.1:0").await?;
        let api_addr = api_listener.local_addr()?;
        let mut state = ApiState::open(None, api_addr.to_string(), false)?;
        state.set_authorization_mode(super::super::rbac::Mode::Rbac);
        let backend = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["adapter.default.svc".into()])?;
        let mut roots = rustls::RootCertStore::empty();
        let tls = state.tls().unwrap();
        roots.add(CertificateDer::from_pem_slice(
            tls.metrics_proxy_ca().as_bytes(),
        )?)?;
        assert_ne!(tls.metrics_proxy_ca(), tls.client_ca().cert_pem());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        );
        let verifier = if insecure { verifier.allow_unauthenticated() } else { verifier }.build()?;
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![cert.cert.der().clone()],
                PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
            )?;

        let path = format!("/apis/{group}/v1beta2/namespaces/default/{target}");
        state.create_object(
            "",
            "services",
            Some("default"),
            json!({
                "metadata": {"name": "adapter"}, "spec": {"ports": [{"port": 443}]}
            }),
        )?;
        state.create_object("", "endpoints", Some("default"), json!({
            "metadata": {"name": "adapter"},
            "subsets": [{"addresses": [{"ip": "127.0.0.1"}], "ports": [{"port": backend.local_addr()?.port()}]}]
        }))?;
        let mut api = state.create_object(
            GROUP,
            PLURAL,
            None,
            json!({
                "metadata": {"name": format!("v1beta2.{group}")},
                "spec": {"group": group, "version": "v1beta2",
                    "groupPriorityMinimum": 100, "versionPriority": 100,
                    "service": {"name": "adapter", "namespace": "default", "port": 443},
                    "caBundle": base64::engine::general_purpose::STANDARD.encode(cert.cert.pem()),
                    "insecureSkipTLSVerify": insecure}
            }),
        )?;
        api["status"]["conditions"] = json!([{"type": "Available", "status": "True"}]);
        state.update_status(GROUP, PLURAL, api)?;
        let api_service = service_for(&state, group, "v1beta2").unwrap();
        let state = Arc::new(state);
        let unbound = UserInfo { username: "unbound-reader".into(), ..Default::default() }.authenticated();
        let mut insecure_service = api_service.clone();
        insecure_service["spec"]["insecureSkipTLSVerify"] = json!(true);
        assert!(proxy_user(&state, &insecure_service, Some(&unbound)).is_none());
        if is_metric_group(group) {
            let denied = adapter_metrics(
                &state,
                &api_service,
                &path,
                &unbound,
                tokio::time::Instant::now() + Duration::from_millis(100),
            ).await.unwrap_err();
            assert_eq!(denied.downcast_ref::<ApiError>().unwrap().code, StatusCode::FORBIDDEN);
            assert!(tokio::time::timeout(Duration::from_millis(20), backend.accept()).await.is_err());
        }

        state.create_object("rbac.authorization.k8s.io", "roles", Some("default"), json!({
            "metadata": {"name":"metrics-reader"},
            "rules":[{"apiGroups":[group], "resources":[resource], "verbs":["get", "list"]}]
        }))?;
        state.create_object("rbac.authorization.k8s.io", "rolebindings", Some("default"), json!({
            "metadata": {"name":"metrics-reader"},
            "roleRef":{"apiGroup":"rbac.authorization.k8s.io", "kind":"Role", "name":"metrics-reader"},
            "subjects":[{"kind":"ServiceAccount","name":"default","namespace":"default"}]
        }))?;
        let (token, _) = state.mint_token("default", "default", Vec::new(), 600, None)?;

        let backend_path = path.clone();
        let extension = tokio::spawn(async move {
            let io = tokio_rustls::TlsAcceptor::from(Arc::new(config))
                .accept(backend.accept().await?.0)
                .await?;
            assert_eq!(io.get_ref().1.peer_certificates().is_none(), insecure);
            let service = service_fn(move |request: Request<Incoming>| {
                assert_eq!(request.uri().path(), backend_path);
                async move {
                    let headers = request.headers();
                    if insecure {
                        assert!(!headers.contains_key("x-remote-user"));
                        assert!(!headers.contains_key("x-remote-group"));
                    } else {
                        assert_eq!(
                            headers["x-remote-user"],
                            "system:serviceaccount:default:default"
                        );
                        assert!(
                            headers
                                .get_all("x-remote-group")
                                .iter()
                                .any(|group| group == "system:serviceaccounts:default")
                        );
                    }
                    assert!(!headers.contains_key("authorization"));
                    assert!(!headers.contains_key(super::super::join::NODE_HEADER));
                    assert!(!headers.contains_key(super::super::join::PASSWORD_HEADER));
                    assert!(!headers.contains_key("x-remote-extra-spoofed"));
                    Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from_static(
                        b"{}",
                    ))))
                }
            });
            http1::Builder::new()
                .serve_connection(TokioIo::new(io), service)
                .await?;
            anyhow::Ok(())
        });
        let api = tokio::spawn(super::super::server::serve_listener(
            state,
            api_listener,
        ));
        let mut connection = TcpStream::connect(api_addr).await?;
        connection.write_all(format!(
            "GET {path} HTTP/1.1\r\nHost: {api_addr}\r\nAuthorization: Bearer {token}\r\nX-Remote-User: system:admin\r\nX-Remote-Extra-Spoofed: value\r\nX-Litek8s-Node: fixture-node\r\nX-Litek8s-Node-Password: fixture-password\r\nConnection: close\r\n\r\n"
        ).as_bytes()).await?;
        let mut response = String::new();
        tokio::time::timeout(
            Duration::from_secs(5),
            connection.read_to_string(&mut response),
        )
        .await??;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        extension.await??;
        api.abort();
        Ok(())
    }

    #[test]
    fn resource_list_to_types() {
        let list = json!({"kind": "APIResourceList", "groupVersion": "wardle.example.com/v1alpha1", "resources": [
            {"name": "flunders", "singularName": "flunder", "namespaced": true, "kind": "Flunder", "verbs": ["get", "list"]},
            {"name": "flunders/status", "namespaced": true, "kind": "Flunder", "verbs": ["get"]},
            {"name": "fischers", "singularName": "", "namespaced": false, "kind": "Fischer", "shortNames": ["fi"]},
        ]});
        let types = types_of(&list, "wardle.example.com", "v1alpha1");
        assert_eq!(types.len(), 3);
        assert!(types.iter().all(|t| t.aggregated && t.group == "wardle.example.com" && t.version == "v1alpha1"));
        assert!(types[0].namespaced && types[0].has_status && types[0].singular == "flunder");
        assert!(!types[2].namespaced && !types[2].has_status && types[2].singular == "fischer" && types[2].short_names == ["fi"]);
    }
}
