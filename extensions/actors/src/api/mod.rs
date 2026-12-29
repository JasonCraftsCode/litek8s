//! Private coordinator transport. Authentication is independent of the
//! journal. The provided handler must still authorize every operation and
//! scope all lookups to the resolved caller.

mod a2a;
mod access;
mod json;
mod tls;

use crate::coordinator::resident::Runtime;
pub(crate) use access::{Purpose, allowed};
pub(crate) use json::object as parse_object;
pub use tls::hybrid_client_config;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, uri::Authority},
    response::{IntoResponse, Response},
};
use rustls::pki_types::CertificateDer;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

use crate::coordinator::{Coordinator, Proof};
pub use crate::identity::Caller;
use crate::identity::{Directory, Identity, now};

const REQUEST_SLOTS: usize = 16;
const RECOVERY_SLOTS: usize = 4;
const BODY_LIMIT: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(7);
type Handler = dyn Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync;

enum Endpoint {
    Local(Arc<Handler>),
    Site(Arc<Coordinator>),
}

#[derive(Clone)]
pub(crate) struct Peer {
    leaf: CertificateDer<'static>,
    proof: Option<Arc<Proof>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    #[serde(default)]
    purpose: Purpose,
    #[serde(default)]
    tls_profile: tls::Profile,
    listen: SocketAddr,
    internal_listen: Option<SocketAddr>,
    server_cert: PathBuf,
    server_key: PathBuf,
    client_ca: PathBuf,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
    enrollment_db: Option<PathBuf>,
    identities: Vec<Identity>,
    a2a: Option<a2a::Profile>,
}

fn valid_authority(value: &str) -> bool {
    value.parse::<Authority>().is_ok_and(|a| {
        !a.host().is_empty()
            && !value.contains(['@', '*', ',', '%'])
            && (value == a.host() || a.port_u16().is_some_and(|port| port != 0))
    })
}

impl Config {
    fn load(path: &Path) -> Result<Self> {
        let mut config: Self = serde_json::from_slice(
            &std::fs::read(path).context("read actor transport configuration")?,
        )
        .context("parse actor transport configuration")?;
        ensure!(
            Some(config.listen) != config.internal_listen,
            "internal listener must be separate"
        );
        ensure!(
            !config.allowed_hosts.is_empty()
                && config.allowed_hosts.iter().all(|h| valid_authority(h)),
            "invalid actor hosts"
        );
        ensure!(
            config
                .allowed_origins
                .iter()
                .all(|o| o.strip_prefix("https://").is_some_and(valid_authority)),
            "expected exact HTTPS origins"
        );
        let base = path.parent().context("expected a configuration file")?;
        if config.purpose == Purpose::Bridge {
            // Agentgateway 1.8.1 sends the DNS backend name without its
            // destination port in Host. The loopback fixture uses host:port.
            ensure!(
                ((config.listen.ip().is_loopback()
                    && config.allowed_hosts == [config.listen.to_string()])
                    || (config.listen.to_string() == "0.0.0.0:19444"
                        && config.allowed_hosts == ["actors-gateway.actors-system.svc"]))
                    && config.identities.len() == 1
                    && config.identities[0].is_gateway_proxy(),
                "bridge requires the private gateway endpoint and one pinned client"
            );
        }
        if config.purpose == Purpose::Management {
            ensure!(
                config.enrollment_db.is_some(),
                "management requires an enrollment database"
            );
        } else {
            ensure!(
                config.internal_listen.is_none()
                    && config.enrollment_db.is_none()
                    && config.allowed_origins.is_empty(),
                "service listeners cannot enable management or browser access"
            );
        }
        for file in [
            &mut config.server_cert,
            &mut config.server_key,
            &mut config.client_ca,
        ]
        .into_iter()
        .chain(config.enrollment_db.iter_mut())
        {
            ensure!(
                !file.as_os_str().is_empty(),
                "empty actor configuration path"
            );
            *file = base.join(&*file);
        }
        if let Some(mut profile) = config.a2a.take() {
            profile.check(&config, base)?;
            config.a2a = Some(profile);
        }
        Ok(config)
    }

    fn app(self, handler: Endpoint) -> Result<Arc<App>> {
        let directory = Arc::new(Directory::open(
            self.identities,
            self.enrollment_db.as_deref(),
        )?);
        let execution = match &handler {
            Endpoint::Local(_) => None,
            Endpoint::Site(site) => Runtime::open(site, &directory)?,
        };
        Ok(Arc::new(App {
            a2a: self.a2a,
            purpose: self.purpose,
            hosts: self.allowed_hosts,
            origins: self.allowed_origins,
            directory,
            execution,
            handler,
            normal: Arc::new(Semaphore::new(REQUEST_SLOTS)),
            recovery: Arc::new(Semaphore::new(RECOVERY_SLOTS)),
        }))
    }

    async fn run(self, listener: TcpListener, handler: Endpoint) -> Result<()> {
        let tls = tls::acceptor(
            &self.client_ca,
            &self.server_cert,
            &self.server_key,
            self.tls_profile,
        )?;
        self.run_with_tls(listener, tls, handler).await
    }

    async fn run_with_tls(
        self,
        listener: TcpListener,
        tls: tokio_rustls::TlsAcceptor,
        handler: Endpoint,
    ) -> Result<()> {
        let internal = self.internal_listen;
        let app = self.app(handler)?;
        let management = async {
            let serving = tls::listen(listener, tls.clone(), app.routes(app.purpose));
            if let Some(profile) = app.a2a.as_ref().filter(|p| p.pushes()) {
                tokio::select! {
                    result = serving => result,
                    result = profile.run(&app) => result,
                }
            } else {
                serving.await
            }
        };
        if let Some(addr) = internal {
            let private = TcpListener::bind(addr)
                .await
                .context("bind actor internal listener")?;
            let verifier = tls::listen(private, tls.clone(), app.routes(Purpose::Internal));
            if let Some(execution) = &app.execution {
                tokio::select! {
                    result = management => result,
                    result = verifier => result,
                    result = execution.serve() => result,
                }?;
            } else {
                tokio::try_join!(management, verifier)?;
            }
        } else {
            management.await?;
        }
        Ok(())
    }
}

/// Load exactly the settings that will be served. Inspection never creates
/// enrollment tables, opens a journal, or binds a listener.
pub(crate) struct Management {
    config: Config,
    tls: tokio_rustls::TlsAcceptor,
    pub report: Value,
}

impl Management {
    pub(crate) async fn serve_site(self, coordinator: Arc<Coordinator>) -> Result<()> {
        let listener = TcpListener::bind(self.config.listen)
            .await
            .context("bind coordinator listener")?;
        self.config
            .run_with_tls(listener, self.tls, Endpoint::Site(coordinator))
            .await
    }

    pub(crate) fn identities(&self) -> &[Identity] {
        &self.config.identities
    }

    pub fn inspect(
        path: &Path,
        tenant: &str,
        database: &Path,
        execution: bool,
        resident: bool,
    ) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let config = Config::load(path)?;
        ensure!(
            config.purpose == Purpose::Management && config.internal_listen.is_some() == execution,
            "listener configuration does not match coordinator profile"
        );
        let enrollment = config
            .enrollment_db
            .as_deref()
            .context("missing enrollment database")?;
        let resolved = |p: &Path| -> Result<PathBuf> {
            if p.try_exists()? {
                ensure!(p.is_file(), "invalid database path");
                Ok(p.canonicalize()?)
            } else {
                let parent = p.parent().context("database directory")?;
                let dir = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                Ok(dir
                    .canonicalize()?
                    .join(p.file_name().context("database name")?))
            }
        };
        ensure!(
            resolved(enrollment)? != resolved(database)?,
            "enrollment and journal must be separate"
        );
        let directory = Directory::open(config.identities.clone(), None)?;
        let roles = directory.roles(tenant);
        ensure!(
            roles.contains("operator") && roles.contains("owner"),
            "missing operator or owner"
        );
        if resident {
            ensure!(
                execution
                    && roles.contains("verifier")
                    && config.identities.iter().any(|e| e.tenant == tenant
                        && e.role == "recovery"
                        && e.subject == "service/recovery")
                    && config
                        .identities
                        .iter()
                        .all(|e| !matches!(e.role.as_str(), "gateway" | "connector" | "runner")),
                "execution requires an independent verifier, recovery identity and no network credentials for local roles"
            );
        } else if execution {
            ensure!(
                config.listen.ip().is_loopback()
                    && config.internal_listen.is_some_and(|s| s.ip().is_loopback()),
                "in-cluster execution settings required"
            );
            for role in ["connector", "runner", "gateway", "recovery", "verifier"] {
                ensure!(
                    roles.contains(role),
                    "missing execution identity for {role}"
                );
            }
        }
        let tls = tls::acceptor(
            &config.client_ca,
            &config.server_cert,
            &config.server_key,
            config.tls_profile,
        )?;
        let groups: Vec<_> = tls
            .config()
            .crypto_provider()
            .kx_groups
            .iter()
            .filter_map(|g| g.name().as_str())
            .collect();
        let report = json!({"tlsProfile":config.tls_profile, "tlsVersion":"1.3", "keyExchangeGroups":groups,
             "clientCaSha256":hex::encode(Sha256::digest(std::fs::read(&config.client_ca)?)),
             "roles":roles,"a2a":config.a2a.is_some(),"a2aNotifications":config.a2a.as_ref().is_some_and(a2a::Profile::pushes),"internalListener":execution,"mcp":!config.allowed_origins.is_empty(),
             "maxConnectionsPerListener":tls::MAX_CONNECTIONS,"maxRequests":REQUEST_SLOTS,"recoverySlots":RECOVERY_SLOTS});
        Ok(Self {
            config,
            tls,
            report,
        })
    }
}

pub(crate) fn inspect_gateway(config: &Path, tenant: &str) -> Result<()> {
    let config = Config::load(config)?;
    ensure!(
        config.purpose == Purpose::Bridge && config.identities[0].tenant == tenant,
        "wrong Agentgateway tenant or purpose"
    );
    Directory::open(config.identities, None)?;
    tls::acceptor(
        &config.client_ca,
        &config.server_cert,
        &config.server_key,
        config.tls_profile,
    )?;
    Ok(())
}

/// Only a separately pinned gateway leaf can forward projected identities.
pub(crate) async fn serve_bridge(
    config: &Path,
    handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
) -> Result<()> {
    let config = Config::load(config)?;
    ensure!(
        config.purpose == Purpose::Bridge,
        "bridge must use a dedicated transport"
    );
    let listener = TcpListener::bind(config.listen)
        .await
        .context("bind Agentgateway endpoint")?;
    let acceptor = tls::acceptor(
        &config.client_ca,
        &config.server_cert,
        &config.server_key,
        config.tls_profile,
    )?;
    let app = config.app(Endpoint::Local(Arc::new(handler)))?;
    tls::listen(listener, acceptor, app.routes(Purpose::Bridge)).await
}

pub async fn serve(
    config: &Path,
    handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
) -> Result<()> {
    let config = Config::load(config)?;
    let listener = TcpListener::bind(config.listen)
        .await
        .context("bind actor HTTPS listener")?;
    config
        .run(listener, Endpoint::Local(Arc::new(handler)))
        .await
}

/// Use a pre-bound management socket, e.g. an ephemeral loopback port in tests.
pub async fn serve_on(
    listener: TcpListener,
    config: &Path,
    handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
) -> Result<()> {
    Config::load(config)?
        .run(listener, Endpoint::Local(Arc::new(handler)))
        .await
}

/// Build the management routes without opening a socket. The embedding TLS
/// acceptor must attach a verified client leaf as a `CertificateDer<'static>`
/// request extension. Missing certificates never reach the handler.
/// A required hybrid profile can only use the built-in TLS listener.
pub fn router(
    config: &Path,
    handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
) -> Result<Router> {
    let config = Config::load(config)?;
    ensure!(
        config.tls_profile == tls::Profile::Standard,
        "hybridOnly requires the actor TLS listener"
    );
    ensure!(
        !config.a2a.as_ref().is_some_and(a2a::Profile::pushes),
        "notifications require the actor listener"
    );
    let app = config.app(Endpoint::Local(Arc::new(handler)))?;
    Ok(app.routes(app.purpose))
}

pub(crate) struct App {
    a2a: Option<a2a::Profile>,
    purpose: Purpose,
    pub(crate) hosts: Vec<String>,
    pub(crate) origins: Vec<String>,
    directory: Arc<Directory>,
    execution: Option<Runtime>,
    handler: Endpoint,
    normal: Arc<Semaphore>,
    recovery: Arc<Semaphore>,
}

impl App {
    fn routes(self: &Arc<Self>, purpose: Purpose) -> Router {
        Router::new()
            .fallback(entry)
            .with_state((self.clone(), purpose))
    }
}

pub(crate) type Reply = (StatusCode, Value);

fn correlation_id() -> String {
    let mut id = [0; 16];
    if getrandom::fill(&mut id).is_ok() {
        hex::encode(id)
    } else {
        "unavailable".into()
    }
}

pub(crate) fn error(status: StatusCode, reason: &str) -> Reply {
    (
        status,
        json!({"reason":reason, "correlationId":correlation_id()}),
    )
}

fn forbidden() -> Reply {
    error(StatusCode::FORBIDDEN, "forbidden")
}

fn unavailable() -> Reply {
    error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}

pub(crate) fn response((status, value): Reply) -> Response {
    (status, Json(value)).into_response()
}

async fn entry(State((app, purpose)): State<(Arc<App>, Purpose)>, request: Request) -> Response {
    let negotiated = request.extensions().get::<tls::Negotiated>().copied();
    let mut res = match timeout(REQUEST_TIMEOUT, route(app, purpose, request)).await {
        Ok(Ok(res)) => res,
        Ok(Err(reply)) => response(reply),
        Err(_) => response(unavailable()),
    };
    // Both REST JSON and stateless MCP responses have a known size. Never
    // stream an unbounded handler result or a live session to a slow peer.
    if !hyper::body::Body::size_hint(res.body())
        .upper()
        .is_some_and(|n| n <= 1024 * 1024)
    {
        res = response(error(StatusCode::SERVICE_UNAVAILABLE, "response_limit"));
    }
    if let Some(tls::Negotiated(group)) = negotiated {
        res.headers_mut()
            .insert("x-actor-tls-group", HeaderValue::from_static(group));
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn check_headers(app: &App, headers: &HeaderMap, mcp: bool) -> Result<(), Reply> {
    let exact = |name, allowed: &[String]| {
        let mut values = headers.get_all(name).iter();
        values
            .next()
            .is_some_and(|v| allowed.iter().any(|a| a.as_bytes() == v.as_bytes()))
            && values.next().is_none()
    };
    if !exact(header::HOST, &app.hosts)
        || ((mcp || headers.contains_key(header::ORIGIN)) && !exact(header::ORIGIN, &app.origins))
        || headers.keys().any(|name| {
            let key = name.as_str();
            key.starts_with("x-")
                || key.starts_with("impersonate-")
                || matches!(
                    key,
                    "authorization"
                        | "proxy-authorization"
                        | "forwarded"
                        | "cookie"
                        | "mcp-session-id"
                )
        })
    {
        return Err(forbidden());
    }
    if headers.contains_key(header::CONTENT_ENCODING)
        || headers.get_all(header::CONTENT_TYPE).iter().count() > 1
        || headers.get_all("mcp-protocol-version").iter().count() > 1
    {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_headers"));
    }
    Ok(())
}

fn bearer(headers: &mut HeaderMap) -> Result<String, Reply> {
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return Err(forbidden());
    }
    let bearer = headers
        .remove(header::AUTHORIZATION)
        .ok_or_else(forbidden)?;
    Ok(bearer
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|s| {
            (1..=16384).contains(&s.len())
                && s.split('.').count() == 3
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .ok_or_else(forbidden)?
        .to_owned())
}

async fn route(app: Arc<App>, purpose: Purpose, request: Request) -> Result<Response, Reply> {
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path();
    // The gateway fully replaces request headers over the private TLS hop.
    // Never allow an alternative credential location or a JSON envelope
    // supplied by the workload. Keep raw bytes for duplicate-key checks.
    let leaf = parts
        .extensions
        .get::<CertificateDer<'static>>()
        .ok_or_else(forbidden)?
        .clone();
    let caller = app
        .directory
        .resolve(leaf.as_ref(), now().map_err(|_| unavailable())?)
        .ok_or_else(forbidden)?;
    let issuer = match &app.handler {
        Endpoint::Site(site) if purpose == Purpose::Management && site.needs_issuer(&caller) => {
            Some(site.clone())
        }
        _ => None,
    };
    let projection = if purpose == Purpose::Bridge {
        Some(bearer(&mut parts.headers)?)
    } else {
        None
    };
    let credential = issuer
        .map(|site| bearer(&mut parts.headers).map(|token| (site, token)))
        .transpose()?;
    let mcp = path == "/mcp";
    let tasks = matches!(path, a2a::CARD | a2a::PATH)
        && purpose == Purpose::Management
        && app.a2a.is_some();
    if matches!(path, a2a::CARD | a2a::PATH) && !tasks {
        return Err(forbidden());
    }
    check_headers(&app, &parts.headers, mcp)?;
    if parts.uri.authority().is_some() {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_target"));
    }
    let query = match parts.uri.query() {
        None => json!({}),
        Some(raw) if parts.method == Method::GET && path == "/v1alpha1/events" => {
            let cursor = raw
                .strip_prefix("cursor=")
                .filter(|n| n.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|n| n.parse::<i64>().ok())
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid_cursor"))?;
            json!({"cursor":cursor})
        }
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "invalid_target")),
    };
    if mcp {
        if purpose != Purpose::Management
            || !app.directory.enabled(&caller)
            || !crate::mcp::authorized(&caller)
        {
            return Err(forbidden());
        }
        if parts.method != Method::POST {
            return Ok((StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response());
        }
    } else if !tasks && !access::allowed(purpose, &caller, parts.method.as_str(), path) {
        return Err(forbidden());
    }
    let bytes = to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "body_limit"))?;
    let value = if parts.method == Method::POST {
        let mime = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !mime
            .split(';')
            .next()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required"));
        }
        parse_object(&bytes).map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_json"))?
    } else if bytes.is_empty() {
        query
    } else {
        return Err(error(StatusCode::BAD_REQUEST, "unexpected_body"));
    };
    let proof = if let Some((site, token)) = credential {
        let permit = app
            .normal
            .clone()
            .try_acquire_owned()
            .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "busy"))?;
        let actor = caller.clone();
        let verb = parts.method.clone();
        let target = path.to_owned();
        let body = value.clone();
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            site.prove(&actor, verb.as_str(), &target, &body, &token)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| forbidden())?;
        Some(Arc::new(verified))
    } else {
        None
    };
    let peer = Peer { leaf, proof };
    if tasks {
        return Ok(response(
            a2a::handle(&app, peer, &caller, &parts, value).await,
        ));
    }
    if mcp {
        // Static discovery and initialization do not dispatch to the
        // coordinator. They still require a live enrollment, even on a
        // stale listener. Tool mutations check again in their transaction.
        if let Endpoint::Site(site) = &app.handler {
            let permit = app
                .normal
                .clone()
                .try_acquire_owned()
                .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "busy"))?;
            let site = site.clone();
            let tenant = caller.tenant.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                site.enrollment(&tenant, now()?, || Ok(()))
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        }
        return crate::mcp::handle(
            app,
            caller,
            peer,
            Request::from_parts(parts, Body::from(bytes)),
            value,
        )
        .await;
    }
    let value = if let Some(projection) = projection {
        if path == "/v1alpha1/mcp" {
            use crate::mcp::modern;
            let mut msg = value;
            let current = modern::validate(&parts.headers, &mut msg, modern::EXECUTION)?;
            let accept = parts
                .headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if !["application/json", "text/event-stream"]
                .iter()
                .all(|mime| accept.split(',').any(|v| v.trim() == *mime))
            {
                return Err(forbidden());
            }
            json!({"projection":projection,"request":msg,"protocol":if current{modern::VERSION}else{"2025-06-18"}})
        } else {
            if !worker_envelope(&value) {
                return Err(forbidden());
            }
            json!({"projection":projection,"request":value})
        }
    } else {
        value
    };
    let reply = app
        .dispatch(purpose, peer, parts.method.as_str(), path, value)
        .await;
    if purpose == Purpose::Bridge
        && path == "/v1alpha1/mcp"
        && reply.0 == StatusCode::ACCEPTED
        && reply.1.is_null()
    {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    Ok(response(reply))
}

fn worker_envelope(body: &Value) -> bool {
    let Some(fields) = body.as_object() else {
        return false;
    };
    body["attempt"].is_string()
        && if let Some(worker) = body.get("worker") {
            fields.len() == 2 && worker.is_object()
        } else {
            fields
                .keys()
                .all(|k| matches!(k.as_str(), "attempt" | "proposal" | "operationId"))
        }
}

#[test]
fn gateway_worker_and_effect_envelopes_are_disjoint() {
    let mut ready = json!({"attempt":"a","worker":{"kind":"ready","harness":"rig@1"}});
    assert!(worker_envelope(&ready));
    for key in [
        "proposal",
        "operationId",
        "projection",
        "completion",
        "assertion",
    ] {
        ready[key] = json!({});
        assert!(!worker_envelope(&ready));
        ready.as_object_mut().unwrap().remove(key);
    }
    assert!(!worker_envelope(&json!({"worker":{}})));
    assert!(!worker_envelope(&json!({"attempt":"a","worker":null})));
    assert!(worker_envelope(
        &json!({"attempt":"a","proposal":{},"operationId":"op"})
    ));
}

pub(crate) fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// Private adapter entry point. Terminate TLS using only the supplied client
/// CA. The router must authorize the verified leaf on every request.
pub async fn local_listener(
    listener: TcpListener,
    ca: &Path,
    cert: &Path,
    key: &Path,
    router: Router,
) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "loopback listener required"
    );
    tls::listen(
        listener,
        tls::acceptor(ca, cert, key, tls::Profile::Standard)?,
        router,
    )
    .await
}
