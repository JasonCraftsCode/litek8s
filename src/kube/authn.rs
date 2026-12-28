//! Authentication and the authorization decision of every HTTP request,
//! before it is routed.
//!
//! Who a request comes from, in order:
//! - a request another HA server forwarded, with the user it authenticated
//!   (trusted only with the cluster secret alongside);
//! - `Authorization: Bearer`: a static token (`--token-auth-file`), a
//!   service account token this cluster signed (account, bound object and
//!   audience checked as TokenReview does) or an OIDC ID token (by its
//!   issuer), the cluster's join token (`system:masters`: whoever holds it
//!   can join a server and read every key anyway), or its agent token with
//!   a joined node's name and password (`system:node:<name>` in
//!   `system:nodes`); what none of them knows goes to the token webhook
//!   when one is configured (`token_auth`);
//! - a TLS client certificate signed by the client CA (CN user, O groups,
//!   and `user.uid` from OID `1.3.6.1.4.1.57683.2` when that attribute is
//!   one non-empty string);
//! - else anonymous, which only reaches the public paths ([`is_public`]).
//!
//! Kubernetes authentication gives client certificates precedence and
//! shares the bearer chain with TokenReview. A certificate whose UID
//! cannot be read does not skip a later bearer authenticator. If that
//! bearer is absent or rejected, the certificate error remains an
//! authentication failure instead of an anonymous request.
//!
//! Then `Impersonate-*` headers, checked with the `impersonate` verb, and
//! RBAC (`rbac`) per `--authorization-mode`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine;
use hyper::{HeaderMap, Method, StatusCode};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::join::{self, TokenKind};
use super::rbac::{self, Attributes, Mode, UserInfo};
use super::server::{ApiError, ApiState};
use super::token_auth::{AuthenticatedToken, audience_intersection};

/// The user a forwarding HA server authenticated (base64 JSON).
pub const FORWARDED_USER_HEADER: &str = "x-litek8s-forwarded-user";
/// The cluster secret, which makes [`FORWARDED_USER_HEADER`] trusted.
pub const FORWARDED_AUTH_HEADER: &str = "x-litek8s-forwarded-auth";
/// Who presents the join token.
pub const CLUSTER_TOKEN_USER: &str = "system:litek8s:cluster-token";
/// The group of nodes (the join token's, and a node's own identity).
pub const NODES: &str = "system:nodes";
const CREDENTIAL_ID: &str = "authentication.kubernetes.io/credential-id";
static REVOKED_CERTIFICATES: std::sync::LazyLock<super::store::ObjectKey> = std::sync::LazyLock::new(||
    super::store::ObjectKey::new("", "configmaps", "kube-system", "litek8s-revoked-client-certificates"));

/// What the connection says about the client (its certificate).
#[derive(Debug, Clone, Default)]
pub struct Conn {
    pub(crate) peer: Option<super::ha::peer_tls::Identity>,
    pub cert_user: Option<UserInfo>,
    pub has_client_cert: bool,
    /// A presented certificate whose UID attribute is not a single non-empty string.
    pub cert_error: Option<String>,
    pub encrypted: bool,
}

impl Conn {
    /// From the verified certificate chain of a TLS connection.
    pub fn from_certificates(certs: Option<&[rustls::pki_types::CertificateDer<'_>]>) -> Self {
        let leaf = certs.and_then(|c| c.first());
        let (cert_user, cert_error) = match leaf {
            Some(c) => match super::tls::certificate_identity(c.as_ref()) {
                Ok(Some(identity)) => {
                    let mut extra = BTreeMap::new();
                    extra.insert(
                        CREDENTIAL_ID.into(),
                        vec![format!("X509SHA256={}", hex::encode(Sha256::digest(c.as_ref())))],
                    );
                    (
                        Some(
                            UserInfo {
                                username: identity.user,
                                uid: identity.uid,
                                groups: identity.groups,
                                extra,
                                ..Default::default()
                            }
                            .authenticated(),
                        ),
                        None,
                    )
                }
                Ok(None) => (None, None),
                Err(error) => (None, Some(error.to_string())),
            },
            None => (None, None),
        };
        Self { cert_user, has_client_cert: leaf.is_some(), cert_error, encrypted: true, peer: None }
    }

    pub(super) fn from_tls(connection: &rustls::ServerConnection) -> anyhow::Result<Self> {
        if connection.alpn_protocol() != Some(super::ha::peer_tls::ALPN) {
            return Ok(Self::from_certificates(connection.peer_certificates()));
        }
        let peer = super::ha::peer_tls::Identity::from_verified_chain(connection.peer_certificates().unwrap_or_default())?;
        Ok(Self { peer: Some(peer), encrypted: true, ..Default::default() })
    }
}

/// Authorization settings and audit bookkeeping of a server.
#[derive(Default)]
pub struct Authz {
    pub mode: Mode,
    /// Static tokens, OIDC and the token webhook.
    pub tokens: super::token_auth::TokenAuth,
    /// What was already logged (RBAC-audit allows, RBAC denials), so the
    /// log names each user × verb × resource once.
    // Keep only keyed fingerprints, since paths and failure reasons vary
    // in length. A collision only suppresses a repeated diagnostic.
    seen: Mutex<HashSet<u64>>,
}

impl Authz {
    fn first_time(&self, key: String) -> bool {
        use std::hash::BuildHasher;
        let mut seen = self.seen.lock().unwrap();
        let fingerprint = seen.hasher().hash_one(key);
        if seen.len() >= 20_000 {
            seen.clear();
        }
        seen.insert(fingerprint)
    }
}

/// Paths anyone may read without credentials.
pub fn is_public(method: &Method, path: &str) -> bool {
    let p = path.trim_end_matches('/');
    let get = *method == Method::GET || *method == Method::HEAD;
    match p {
        "/version" | "/.well-known/openid-configuration" | "/openid/v1/jwks" | "/cacerts" => get,
        _ => get && ["/healthz", "/livez", "/readyz"].iter().any(|probe| p == *probe || p.starts_with(&format!("{probe}/"))),
    }
}

/// Agent RPCs authenticate at their handlers, including first-time joins.
pub(crate) fn is_agent_rpc(method: &Method, path: &str) -> bool {
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    if (parts.next(), parts.next(), parts.next()) != (Some("apis"), Some("agent.litek8s.dev"), Some("v1")) {
        return false;
    }
    matches!((method, parts.next(), parts.next()),
        (&Method::GET, Some("connect"), None)
        | (&Method::POST, Some("join" | "renew"), None))
}

pub(super) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn unauthorized() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "Unauthorized")
}

fn check_certificate_revocation(state: &ApiState, user: &UserInfo) -> Result<(), String> {
    let Some(fingerprint) = user.extra.get(CREDENTIAL_ID).and_then(|ids| ids.first())
        .and_then(|id| id.strip_prefix("X509SHA256=")) else { return Ok(()) };
    if state.store().get(&REVOKED_CERTIFICATES).is_some_and(|revocations| revocations["data"][fingerprint] == "revoked") {
        return Err("client certificate is revoked".into());
    }
    Ok(())
}

/// Who presents `headers` on `conn`: `Ok(None)` without credentials,
/// `Err` with invalid ones.
pub async fn authenticate(state: &ApiState, headers: &HeaderMap, conn: &Conn) -> Result<Option<UserInfo>, String> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let presented = header(FORWARDED_AUTH_HEADER);
    if state.trusts_raft_forward(headers, conn) || !presented.is_empty() && state.trusts_etcd_peer(presented, conn) {
        let user = base64::engine::general_purpose::STANDARD
            .decode(header(FORWARDED_USER_HEADER))
            .ok()
            .and_then(|b| serde_json::from_slice::<UserInfo>(&b).ok());
        if let Some(user) = user.filter(|u| !u.username.is_empty()) {
            check_certificate_revocation(state, &user)?;
            return Ok(Some(user));
        }
        if conn.peer.is_some() {
            return Ok(None);
        }
    }
    let authorization = header("authorization");
    let legacy_bearer = || authorization.strip_prefix("Bearer ").or_else(|| authorization.strip_prefix("bearer ")).map(str::trim);
    let token = if state.authz.tokens.kubernetes_authentication { bearer_token(authorization) } else { legacy_bearer() };
    if let Some(token) = token
        && !conn.encrypted && join::token_kind(state, token) == Some(TokenKind::WorkerPassword)
    {
        return Err("worker authentication requires verified TLS".into());
    }
    let node_credentials = Some((header(join::NODE_HEADER), header(join::PASSWORD_HEADER)));
    if state.authz.tokens.kubernetes_authentication {
        // A parsed certificate wins. A UID parse error continues to bearer,
        // matching the Kubernetes authenticator chain, and stays an error
        // when bearer does not succeed.
        if let Some(user) = &conn.cert_user {
            check_certificate_revocation(state, user)?;
            return Ok(Some(user.clone()));
        }
        if let Some(token) = token {
            match authenticate_bearer(state, token, None, node_credentials).await {
                Ok(identity) => return Ok(Some(identity.user)),
                Err(error) => {
                    if let Some(cert_error) = &conn.cert_error {
                        return Err(cert_error.clone());
                    }
                    return Err(error);
                }
            }
        }
        if let Some(error) = &conn.cert_error {
            return Err(error.clone());
        }
        return Ok(None);
    }
    if let Some(token) = token {
        return authenticate_legacy_bearer(state, token, node_credentials).await.map(Some);
    }
    if let Some(error) = &conn.cert_error {
        return Err(error.clone());
    }
    if !authorization.is_empty() {
        return Err("unsupported authorization scheme (bearer tokens and client certificates only)".into());
    }
    if let Some(user) = &conn.cert_user {
        check_certificate_revocation(state, user)?;
    }
    Ok(conn.cert_user.clone())
}

async fn authenticate_legacy_bearer(state: &ApiState, token: &str, node_credentials: Option<(&str, &str)>) -> Result<UserInfo, String> {
    let tokens = &state.authz.tokens;
    if join::is_worker_enrollment(token) {
        return Err("worker enrollment credentials are accepted only by the join endpoint".into());
    }
    if super::ha::enrollment::is_invitation(token) {
        return Err("server enrollment credentials are accepted only by the bootstrap endpoint".into());
    }
    if let Some(user) = tokens.static_user(token) {
        return Ok(user);
    }
    let mut error = "invalid bearer token".to_owned();
    if token.matches('.').count() == 2 {
        if let Some(oidc) = tokens.oidc_for(token) {
            return oidc.authenticate(token).await;
        }
        match state.authenticate_service_account(token, &super::sa_token::DEFAULT_AUDIENCES) {
            Ok(identity) => return Ok(identity.user),
            Err(err) => error = err,
        }
    } else if let Some(kind) = join::token_kind(state, token) {
        return join_identity(state, kind, node_credentials);
    }
    if let Some(webhook) = tokens.webhook() {
        return webhook.authenticate(token, None).await?
            .map(|identity| identity.user)
            .ok_or_else(|| "invalid bearer token".into());
    }
    Err(error)
}

fn join_identity(state: &ApiState, kind: TokenKind, node_credentials: Option<(&str, &str)>) -> Result<UserInfo, String> {
    match kind {
        TokenKind::Join if state.authz.tokens.disable_join_token_auth => Err("server join credentials cannot authenticate to the Kubernetes API".into()),
        TokenKind::Join => Ok(UserInfo { username: CLUSTER_TOKEN_USER.into(), groups: vec![rbac::MASTERS.into(), NODES.into()], ..Default::default() }.authenticated()),
        TokenKind::Agent | TokenKind::WorkerPassword => {
            let denied = "the agent token authenticates only a joined node (its name and node password)";
            let (node, password) = node_credentials.ok_or(denied)?;
            let authority = join::node_password_authority(state, node, password, kind == TokenKind::WorkerPassword).ok_or(denied)?;
            Ok(UserInfo {
                username: format!("system:node:{node}"), groups: vec![NODES.into()],
                node_password: Some(authority), ..Default::default()
            }.authenticated())
        }
    }
}

pub(crate) fn bearer_token(authorization: &str) -> Option<&str> {
    let mut parts = authorization.trim().splitn(3, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// TokenReview and the HTTP bearer authenticator use the same policy.
/// A review supplies only a bearer token, so it has no node credentials.
pub(crate) async fn authenticate_bearer(
    state: &ApiState,
    token: &str,
    audiences: Option<&[&str]>,
    node_credentials: Option<(&str, &str)>,
) -> Result<AuthenticatedToken, String> {
    let tokens = &state.authz.tokens;
    if join::is_worker_enrollment(token) {
        return Err("worker enrollment credentials are accepted only by the join endpoint".into());
    }
    if super::ha::enrollment::is_invitation(token) {
        return Err("server enrollment credentials are accepted only by the bootstrap endpoint".into());
    }
    let wanted = audiences.unwrap_or(&super::sa_token::DEFAULT_AUDIENCES);
    let implicit = audience_intersection(&super::sa_token::DEFAULT_AUDIENCES, wanted);
    if !implicit.is_empty()
        && let Some(user) = tokens.static_user(token)
    {
        return Ok(AuthenticatedToken { user, audiences: implicit });
    }
    let mut error = None;
    // Only tokens claiming our issuer are candidates for the local signer.
    if super::token_auth::unverified_claims(token).as_ref().and_then(|claims| claims["iss"].as_str()) == Some(super::sa_token::ISSUER) {
        return state.authenticate_service_account(token, wanted);
    }
    if let Some(issuer) = tokens.structured_issuer(token) {
        return issuer.authenticate(token, audiences).await;
    }
    if !implicit.is_empty()
        && let Some(oidc) = tokens.oidc_for(token)
    {
        match oidc.authenticate(token).await {
            Ok(user) => return Ok(AuthenticatedToken { user, audiences: implicit }),
            Err(err) => error = Some(err),
        }
    }
    // The join and agent secrets belong to litek8s. Keep them out of
    // external TokenReview webhooks even if their audience does not match.
    if let Some(kind) = join::token_kind(state, token) {
        if implicit.is_empty() {
            return Err("invalid bearer token".into());
        }
        let user = join_identity(state, kind, node_credentials)?;
        return Ok(AuthenticatedToken { user, audiences: implicit });
    }
    if let Some(webhook) = tokens.webhook() {
        match webhook.authenticate(token, Some(wanted)).await {
            Ok(Some(identity)) => return Ok(identity),
            Ok(None) => {}
            Err(err) if error.is_none() => error = Some(err),
            Err(_) => {}
        }
    }
    Err(error.unwrap_or_else(|| "invalid bearer token".into()))
}

#[derive(Default)]
pub(crate) struct RequestIdentity {
    pub user: Option<UserInfo>,
    pub impersonator: Option<UserInfo>,
}

/// Authenticate and authorize a request, retaining the actor when an etcd
/// peer will repeat impersonation at the writer.
pub(crate) async fn check(
    state: &Arc<ApiState>,
    method: &Method,
    path: &str,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    conn: &Conn,
    mut audit: Option<&mut super::audit::RequestAudit>,
) -> Result<RequestIdentity, ApiError> {
    let kubernetes = state.authz.tokens.kubernetes_authentication;
    let agent_rpc = is_agent_rpc(method, path);
    if kubernetes && agent_rpc {
        return Ok(RequestIdentity::default());
    }
    let mode = state.authz.mode;
    let public = is_public(method, path) || agent_rpc;
    if !public && mode != Mode::Rbac && state.store().isolated(None) {
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable",
            "isolated namespaces require enforcing RBAC"));
    }
    let user = match authenticate(state, headers, conn).await {
        Ok(user) => user,
        Err(reason) => match mode {
            Mode::Rbac if kubernetes || !public => {
                log_once(state, format!("401 {reason} {method} {path}"), || format!("apiserver: authentication failed ({reason}): {method} {path}"));
                if let Some(audit) = audit {
                    let failure = authentication_attempt(headers, query, conn);
                    Box::pin(audit.begin(method.as_str(), path, query, None, Some(failure))).await;
                }
                return Err(unauthorized());
            }
            Mode::RbacAudit if !public => {
                log_once(state, format!("401 {reason} {method} {path}"), || format!("apiserver: RBAC-audit: would reject ({reason}): {method} {path}"));
                None
            }
            _ => None,
        },
    };
    if user.is_none() && path.trim_end_matches('/') != "/cacerts" && !state.authz.tokens.anonymous_allowed(path) {
        if let Some(audit) = audit {
            Box::pin(audit.begin(method.as_str(), path, query, None, Some("anonymous authentication is disabled for this path".into()))).await;
        }
        return Err(unauthorized());
    }
    if let Some(audit) = &mut audit {
        let missing_credentials = user.is_none() && mode == Mode::Rbac && !public;
        let anonymous = UserInfo::anonymous();
        let actor = user.as_ref().or_else(|| (!missing_credentials).then_some(&anonymous));
        let failure = missing_credentials.then(|| authentication_attempt(headers, query, conn));
        if !Box::pin(audit.begin(method.as_str(), path, query, actor, failure)).await {
            return Err(super::audit::unavailable());
        }
    }
    let impersonating = headers.get("impersonate-user").and_then(|v| v.to_str().ok()).is_some_and(|name| !name.is_empty());
    let impersonator = if impersonating && state.etcd_multi().is_some() { user.clone() } else { None };
    let identity = |user| RequestIdentity { user, impersonator };
    let user = match user {
        Some(u) => {
            let effective = impersonate(state, u, headers)?;
            if let Some(audit) = &mut audit && impersonating {
                audit.impersonated(&effective);
            }
            Some(effective)
        }
        None => None,
    };
    if mode == Mode::AlwaysAllow || public {
        if let Some(audit) = &mut audit {
            audit.authorize("allow", if public { "public API path" } else { "AlwaysAllow" });
        }
        return Ok(identity(user));
    }
    let Some(user) = user else {
        if mode == Mode::Rbac {
            return Err(unauthorized());
        }
        if let Some(audit) = &mut audit {
            audit.authorize("allow", "RBAC-audit: missing credentials");
        }
        log_once(state, format!("anon {method} {path}"), || format!("apiserver: RBAC-audit: would reject an anonymous request: {method} {path}"));
        return Ok(identity(Some(UserInfo::anonymous())));
    };
    let attrs = rbac::attributes_of(method.as_str(), path, query);
    authorize_with_audit(state, &user, &attrs, audit)?;
    Ok(identity(Some(user)))
}

pub(crate) fn authorize(state: &Arc<ApiState>, user: &UserInfo, attrs: &Attributes) -> Result<(), ApiError> {
    authorize_with_audit(state, user, attrs, None)
}

fn authorize_with_audit(
    state: &Arc<ApiState>,
    user: &UserInfo,
    attrs: &Attributes,
    audit: Option<&mut super::audit::RequestAudit>,
) -> Result<(), ApiError> {
    let mode = state.authz.mode;
    if mode == Mode::AlwaysAllow {
        return Ok(());
    }
    let decision = authorization_decision(state, user, attrs);
    if let Some(audit) = audit {
        if !decision.allowed && mode == Mode::RbacAudit {
            audit.authorize("allow", "RBAC-audit: would deny");
        } else {
            audit.authorize(if decision.allowed { "allow" } else { "forbid" }, &decision.reason);
        }
    }
    if decision.allowed {
        if mode == Mode::RbacAudit && !user.is_master() {
            let key = format!("allow {} {}", user.username, attrs_key(attrs));
            log_once(state, key, || format!("apiserver: RBAC-audit: ALLOW user={:?} {} ({})", user.username, attrs.describe(), decision.reason));
        }
        return Ok(());
    }
    match mode {
        Mode::RbacAudit => {
            eprintln!("apiserver: RBAC-audit: DENY user={:?} groups={:?} {}", user.username, user.groups, attrs.describe());
            Ok(())
        }
        _ => {
            log_once(state, format!("deny {} {}", user.username, attrs_key(attrs)), || {
                format!("apiserver: RBAC: forbidden: user={:?} groups={:?} {}", user.username, user.groups, attrs.describe())
            });
            Err(forbidden(user, attrs))
        }
    }
}

/// Audit the category of credentials attempted without recording their
/// values or the errors returned by authenticators.
fn authentication_attempt(headers: &HeaderMap, query: &HashMap<String, String>, conn: &Conn) -> String {
    let mut methods = Vec::new();
    let authorization = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().trim();
    if let Some((scheme, value)) = authorization.split_once(' ') {
        if scheme.eq_ignore_ascii_case("basic")
            && base64::engine::general_purpose::STANDARD.decode(value).is_ok_and(|v| v.contains(&b':'))
        {
            methods.push("basic");
        }
        if scheme.eq_ignore_ascii_case("bearer") {
            methods.push("bearer");
        }
    }
    if query.get("access_token").is_some_and(|token| !token.trim().is_empty()) {
        methods.push("access_token");
    }
    if conn.has_client_cert || conn.cert_user.is_some() {
        methods.push("x509");
    }
    if methods.is_empty() {
        "Authentication failed, no credentials provided".into()
    } else {
        format!("Authentication failed, attempted: {}", methods.join(", "))
    }
}

/// The configured authorizer's decision, without the HTTP request's
/// public-path or audit-mode routing exceptions.
pub(super) fn authorization_decision(state: &ApiState, user: &UserInfo, attrs: &Attributes) -> rbac::Decision {
    match state.authz.mode {
        Mode::AlwaysAllow => rbac::Decision { allowed: true, reason: String::new() },
        Mode::Rbac | Mode::RbacAudit => super::node_authz::decide(state, user, attrs)
            .or_else(|| super::isolation::decide(state, user, attrs))
            .unwrap_or_else(|| state.rbac.policy(state).authorize(user, attrs)),
    }
}

/// The attributes without the object name (one log line per kind of access).
fn attrs_key(a: &Attributes) -> String {
    if a.resource_request {
        format!("{} {}/{}/{} {}", a.verb, a.api_group, a.resource, a.subresource, a.namespace)
    } else {
        format!("{} {}", a.verb, a.path)
    }
}

fn log_once(state: &ApiState, key: String, line: impl FnOnce() -> String) {
    if state.authz.first_time(key) {
        eprintln!("{}", line());
    }
}

/// kube-apiserver's 403 for `attrs`.
pub(crate) fn forbidden(user: &UserInfo, a: &Attributes) -> ApiError {
    if !a.resource_request {
        return ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("forbidden: User {:?} cannot {} path {:?}", user.username, a.verb, a.path));
    }
    let qualified = if a.api_group.is_empty() { a.resource.clone() } else { format!("{}.{}", a.resource, a.api_group) };
    let subject = if a.name.is_empty() { qualified } else { format!("{qualified} {:?}", a.name) };
    let resource = if a.subresource.is_empty() { a.resource.clone() } else { format!("{}/{}", a.resource, a.subresource) };
    let scope = if a.namespace.is_empty() { "at the cluster scope".to_string() } else { format!("in the namespace {:?}", a.namespace) };
    let message = format!("{subject} is forbidden: User {:?} cannot {} resource {resource:?} in API group {:?} {scope}", user.username, a.verb, a.api_group);
    ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message).with_details(json!({"name": a.name, "group": a.api_group, "kind": a.resource}))
}

/// Apply `Impersonate-*` headers: the user must hold `impersonate` on
/// each user, group, uid and extra named.
fn impersonate(state: &Arc<ApiState>, user: UserInfo, headers: &HeaderMap) -> Result<UserInfo, ApiError> {
    let name = headers.get("impersonate-user").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let groups: Vec<String> = headers.get_all("impersonate-group").iter().filter_map(|v| v.to_str().ok()).map(str::to_string).collect();
    let uid = headers.get("impersonate-uid").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let mut extra: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (k, v) in headers.iter() {
        if let (Some(key), Ok(v)) = (k.as_str().strip_prefix("impersonate-extra-"), v.to_str()) {
            let key = percent_decode(key);
            extra.entry(key).or_default().push(v.to_string());
        }
    }
    if name.is_empty() {
        if !groups.is_empty() || !uid.is_empty() || !extra.is_empty() {
            return Err(ApiError::bad_request("requested impersonation of groups, uid or extra without a user"));
        }
        return Ok(user);
    }
    let mode = state.authz.mode;
    if mode != Mode::AlwaysAllow && !user.is_master() {
        let mut wanted = Vec::new();
        match name.strip_prefix("system:serviceaccount:").and_then(|r| r.split_once(':')) {
            Some((ns, sa)) => wanted.push(Attributes::resource("impersonate", "", "serviceaccounts", ns, sa)),
            None => wanted.push(Attributes::resource("impersonate", "", "users", "", &name)),
        }
        for g in &groups {
            wanted.push(Attributes::resource("impersonate", "", "groups", "", g));
        }
        if !uid.is_empty() {
            wanted.push(Attributes::resource("impersonate", "authentication.k8s.io", "uids", "", &uid));
        }
        for (k, vs) in &extra {
            for v in vs {
                wanted.push(Attributes::resource("impersonate", "authentication.k8s.io", &format!("userextras/{k}"), "", v));
            }
        }
        for a in &wanted {
            if !authorization_decision(state, &user, a).allowed {
                if mode == Mode::RbacAudit {
                    eprintln!("apiserver: RBAC-audit: DENY user={:?} {}", user.username, a.describe());
                    continue;
                }
                return Err(forbidden(&user, a));
            }
        }
    }
    let mut out = UserInfo { username: name.clone(), uid, groups, extra, ..Default::default() };
    if let Some((ns, _)) = name.strip_prefix("system:serviceaccount:").and_then(|r| r.split_once(':')) {
        for g in ["system:serviceaccounts".to_string(), format!("system:serviceaccounts:{ns}")] {
            if !out.groups.contains(&g) {
                out.groups.push(g);
            }
        }
    }
    if out.is_anonymous() {
        if !out.groups.iter().any(|g| g == rbac::UNAUTHENTICATED) {
            out.groups.push(rbac::UNAUTHENTICATED.into());
        }
        Ok(out)
    } else {
        Ok(out.authenticated())
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn revocation_applies_to_an_existing_certificate_connection() {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let ca = api.tls().unwrap().client_ca();
        let connection = || {
            let (pem, _) = ca.issue("jane", Some("devs")).unwrap();
            let cert = CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
            let fingerprint = hex::encode(Sha256::digest(&cert));
            (Conn::from_certificates(Some(&[cert])), fingerprint)
        };
        let headers = HeaderMap::new();
        let (old, fingerprint) = connection();
        assert_eq!(authenticate(&api, &headers, &old).await.unwrap().unwrap().username, "jane");
        api.create_object("", "configmaps", Some("kube-system"), serde_json::json!({
            "metadata": {"name": REVOKED_CERTIFICATES.name},
            "data": {fingerprint: "revoked"},
        })).unwrap();
        assert!(authenticate(&api, &headers, &old).await.is_err());
        assert_eq!(authenticate(&api, &headers, &connection().0).await.unwrap().unwrap().username, "jane");
    }

    #[test]
    fn public_paths() {
        for p in ["/healthz", "/livez", "/readyz", "/readyz/ping", "/version", "/.well-known/openid-configuration", "/openid/v1/jwks", "/cacerts"] {
            assert!(is_public(&Method::GET, p), "{p}");
        }
        assert!(is_agent_rpc(&Method::POST, "/apis/agent.litek8s.dev/v1/join"));
        for p in ["/api", "/apis", "/metrics", "/api/v1/secrets", "/healthzz", "/openapi/v2", "/litek8s/v1/logs", "/prometheus/api/v1/query"] {
            assert!(!is_public(&Method::GET, p), "{p}");
        }
        assert!(!is_public(&Method::POST, "/version"));
    }

    #[test]
    fn decodes_extra_keys() {
        assert_eq!(percent_decode("example.com%2fscope"), "example.com/scope");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn client_certificate_sets_credential_id_and_tracks_presentation() {
        let ca = super::super::tls::ClientCa::derive([7u8; 32]).unwrap();
        let (cert_pem, _) = ca.issue("jane", Some("devs")).unwrap();
        let b64: String = cert_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let expected_id = format!("X509SHA256={}", hex::encode(Sha256::digest(&der)));
        let certs = [rustls::pki_types::CertificateDer::from(der)];
        let conn = Conn::from_certificates(Some(&certs));
        assert!(conn.has_client_cert);
        let user = conn.cert_user.as_ref().unwrap();
        assert_eq!(user.username, "jane");
        assert!(user.groups.contains(&"devs".to_string()));
        assert!(user.groups.contains(&rbac::AUTHENTICATED.to_string()));
        assert_eq!(
            user.extra.get("authentication.kubernetes.io/credential-id"),
            Some(&vec![expected_id])
        );
        assert_eq!(
            authentication_attempt(
                &HeaderMap::new(),
                &HashMap::new(),
                &Conn { cert_user: None, has_client_cert: true, cert_error: None, encrypted: true, peer: None },
            ),
            "Authentication failed, attempted: x509"
        );
        assert!(user.uid.is_empty());

        let (uid_pem, _) = ca.issue_with_uid("jane", Some("devs"), Some("uid-1")).unwrap();
        let b64: String = uid_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let uid_conn = Conn::from_certificates(Some(&[rustls::pki_types::CertificateDer::from(der)]));
        let uid_user = uid_conn.cert_user.as_ref().unwrap();
        assert_eq!(uid_user.uid, "uid-1");
        assert!(uid_conn.cert_error.is_none());

        let (empty_pem, _) = ca.issue_with_uid("jane", None, Some("")).unwrap();
        let b64: String = empty_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let rejected = Conn::from_certificates(Some(&[rustls::pki_types::CertificateDer::from(der)]));
        assert!(rejected.cert_user.is_none());
        assert!(rejected.has_client_cert);
        assert_eq!(rejected.cert_error.as_deref(), Some("UID cannot be an empty string"));
    }

    #[test]
    fn authentication_attempt_records_categories_without_secret_values() {
        let mut headers = HeaderMap::new();
        let basic = base64::engine::general_purpose::STANDARD.encode("user:synthetic-password");
        headers.insert(hyper::header::AUTHORIZATION, format!("Basic {basic}").parse().unwrap());
        let query = HashMap::from([("access_token".into(), "synthetic-access-token".into())]);
        let message = authentication_attempt(&headers, &query, &Conn::default());
        assert_eq!(message, "Authentication failed, attempted: basic, access_token");
        assert!(!message.contains("synthetic-password"));
        assert!(!message.contains("synthetic-access-token"));
        assert!(!message.contains(&basic));
    }

    #[tokio::test]
    async fn certificate_uid_error_still_tries_a_valid_bearer() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = dir.path().join("tokens.csv");
        std::fs::write(&tokens, "static-1,ops,9,ops\n").unwrap();
        let mut state = super::super::server::ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let config = |kubernetes_authentication| super::super::token_auth::TokenAuthConfig {
            kubernetes_authentication,
            token_file: Some(tokens.clone()),
            ..Default::default()
        };
        state.configure_token_auth(&config(true)).unwrap();
        let broken = Conn {
            peer: None,
            cert_user: None,
            has_client_cert: true,
            encrypted: true,
            cert_error: Some("UID cannot be an empty string".into()),
        };
        let bearer = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(hyper::header::AUTHORIZATION, value.parse().unwrap());
            headers
        };
        let user = authenticate(&state, &bearer("Bearer static-1"), &broken).await.unwrap().unwrap();
        assert_eq!(user.username, "ops");
        assert_eq!(
            authenticate(&state, &HeaderMap::new(), &broken).await.unwrap_err(),
            "UID cannot be an empty string"
        );
        assert!(authenticate(&state, &bearer("Bearer not-a-token"), &broken).await.is_err());

        let certificate = Conn {
            peer: None,
            cert_user: Some(UserInfo { username: "jane".into(), ..Default::default() }.authenticated()),
            has_client_cert: true,
            encrypted: true,
            cert_error: None,
        };
        let user = authenticate(&state, &bearer("Bearer static-1"), &certificate).await.unwrap().unwrap();
        assert_eq!(user.username, "jane");

        let ca = super::super::tls::ClientCa::derive([7u8; 32]).unwrap();
        let (uid_pem, _) = ca.issue_with_uid("jane", Some("devs"), Some("uid-1")).unwrap();
        let b64: String = uid_pem.lines().filter(|line| !line.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let uid_conn = Conn::from_certificates(Some(&[rustls::pki_types::CertificateDer::from(der)]));
        let user = authenticate(&state, &bearer("Bearer static-1"), &uid_conn).await.unwrap().unwrap();
        assert_eq!(user.username, "jane");
        assert_eq!(user.uid, "uid-1");

        state.configure_token_auth(&config(false)).unwrap();
        let user = authenticate(&state, &bearer("Bearer static-1"), &broken).await.unwrap().unwrap();
        assert_eq!(user.username, "ops");
        assert!(authenticate(&state, &HeaderMap::new(), &broken).await.is_err());
    }
}
