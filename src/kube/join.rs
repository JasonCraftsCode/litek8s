//! Joining nodes to the cluster.
//!
//! The API server keeps one join secret (in `<data-dir>/join-token`) and
//! prints a token for it, in the same shape as k3s's:
//!
//! ```text
//! K10<sha256 of the cluster CA PEM>::<secret>
//! ```
//!
//! An agent started with `litek8s agent --join https://<server>:6443 --token
//! <token>` fetches the CA from `/cacerts`, checks it against the hash in the
//! token, and from then on talks TLS pinned to that CA. It joins once
//! (`POST /apis/agent.litek8s.dev/v1/join`), which registers the node, checks
//! its node password and hands out the node's pod CIDR, and then opens the
//! persistent agent connection with the same credentials.
//!
//! Each node keeps a random node password; the server stores its hash in a
//! Secret on first join, so another machine with the token cannot take over
//! an existing node's name (it has to be deleted first, as in k3s).
//!
//! Next to the join token the server prints an agent token (k3s's
//! `--agent-token`), `K10<CA hash>::node:<agent secret>`, the agent secret
//! derived from the join secret (so every HA server agrees on it). It joins
//! nodes and nothing else: it cannot add a server to the control plane, and
//! as a bearer token it authenticates only a node that already joined
//! (`system:node:<name>`, with the node name and password headers), not
//! `system:masters` as the join token does.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::controllers::util;
use super::ip::{Cidr, Family};
use super::server::{ApiError, ApiState};
use super::store::{CommitFence, Mutation, MutationKind, ObjectKey, RevisionGuard, StoreError, resource_version};

const TOKEN_PREFIX: &str = "K10";
/// Header carrying the node password on join and connect.
pub const PASSWORD_HEADER: &str = "x-litek8s-node-password";
pub(super) const NEXT_PASSWORD_HEADER: &str = "x-litek8s-next-node-password";
pub(super) const WORKER_RENEWAL_HEADER: &str = "x-litek8s-worker-password-renewal";
const WORKER_PASSWORD_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
const NEXT_PASSWORD_FILE: &str = "node-password-next";
/// Header naming the node whose password [`PASSWORD_HEADER`] carries, on
/// API requests made with the agent token.
pub const NODE_HEADER: &str = "x-litek8s-node";
const PASSWORD_SUFFIX: &str = ".node-password.litek8s";
pub const SERVICE_CIDR: &str = "10.43.0.0/16";

pub(crate) fn service_network_profile_key() -> super::store::ObjectKey {
    super::store::ObjectKey::new(super::registry::INTERNAL_GROUP, "cluster-network", "", "service-network")
}

/// The cluster's pod network: each node gets one `/node_mask` of `cluster`.
#[derive(Debug, Clone)]
pub struct ClusterNetwork {
    pub cluster_cidr: String,
    pub node_mask: u8,
    pub cluster_cidr_v6: Option<String>,
    pub node_mask_v6: u8,
    pub service_cidr_v6: Option<String>,
}

impl Default for ClusterNetwork {
    fn default() -> Self {
        Self {
            cluster_cidr: "10.42.0.0/16".into(),
            node_mask: 24,
            cluster_cidr_v6: None,
            node_mask_v6: 64,
            service_cidr_v6: None,
        }
    }
}

impl ClusterNetwork {
    pub(crate) fn validate(&mut self, options: &super::agent::NodeIntegrationOptions) -> Result<()> {
        use super::agent::PodNetworkMode;
        let v4: Cidr = self.cluster_cidr.parse().context("invalid --cluster-cidr")?;
        anyhow::ensure!(v4.family == Family::V4 && self.node_mask <= 32, "expected an IPv4 Pod CIDR and a node mask of at most 32");
        match (&mut self.cluster_cidr_v6, &mut self.service_cidr_v6) {
            (None, None) => {},
            (Some(pods), Some(services)) => {
                anyhow::ensure!(options.pod_network == PodNetworkMode::Cni && !options.service_dataplane.is_builtin(),
                    "dual stack requires --pod-network=cni and --service-dataplane=external");
                let p: Cidr = pods.parse().context("invalid --cluster-cidr-v6")?;
                let s: Cidr = services.parse().context("invalid --service-cidr-v6")?;
                anyhow::ensure!(p.family == Family::V6 && s.family == Family::V6 && p.prefix > 0 && p.prefix <= self.node_mask_v6 && self.node_mask_v6 <= 126 && s.prefix > 0 && s.prefix <= 124,
                    "expected IPv6 Pod and Service CIDRs, at least four addresses per node, and at least sixteen Service addresses");
                anyhow::ensure!(!p.contains(s.at(0).unwrap()) && !s.contains(p.at(0).unwrap()), "IPv6 Pod and Service CIDRs overlap");
                *pods = p.to_string();
                *services = s.to_string();
            }
            _ => bail!("--cluster-cidr-v6 and --service-cidr-v6 must be set together"),
        }
        Ok(())
    }

    pub(crate) fn service_cidrs(&self) -> Vec<&str> {
        std::iter::once(SERVICE_CIDR).chain(self.service_cidr_v6.as_deref()).collect()
    }
}

/// A parsed join token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Hex sha256 of the CA PEM, when the token pins one.
    pub ca_hash: Option<String>,
    pub secret: String,
}

impl Token {
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        let Some(rest) = raw.strip_prefix(TOKEN_PREFIX).filter(|r| r.contains("::")) else {
            if raw.is_empty() {
                bail!("empty join token");
            }
            return Ok(Self { ca_hash: None, secret: raw.to_string() });
        };
        let (hash, secret) = rest.split_once("::").unwrap_or_default();
        // k3s tokens carry `server:<password>` (agent tokens `node:`); the
        // password is the secret.
        let secret = secret.strip_prefix("server:").or_else(|| secret.strip_prefix("node:")).unwrap_or(secret);
        if secret.is_empty() {
            bail!("join token has no secret after `::`");
        }
        if !hash.is_empty() && (hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit())) {
            bail!("join token: the CA hash must be 64 hex digits");
        }
        Ok(Self { ca_hash: (!hash.is_empty()).then(|| hash.to_lowercase()), secret: secret.to_string() })
    }

    pub fn format(ca_pem: Option<&str>, secret: &str) -> String {
        format!("{TOKEN_PREFIX}{}::{secret}", ca_pem.map(sha256_hex).unwrap_or_default())
    }

    /// The agent token of the cluster whose join secret is `join_secret`.
    pub fn format_agent(ca_pem: Option<&str>, join_secret: &str) -> String {
        format!("{TOKEN_PREFIX}{}::node:{}", ca_pem.map(sha256_hex).unwrap_or_default(), agent_secret(join_secret))
    }
}

/// The secret of agent tokens: one-way from the join secret, so holding an
/// agent token does not give the join token.
pub fn agent_secret(join_secret: &str) -> String {
    sha256_hex(&format!("litek8s agent token\n{join_secret}"))[..32].to_string()
}

const WORKER_ENROLLMENT: &str = "litek8s-worker-v1";
const WORKER_PASSWORD: &str = "litek8s-worker-password-v1";

#[derive(Serialize, Deserialize)]
struct WorkerEnrollment {
    node: String,
    expires: i64,
    nonce: String,
}

fn worker_mac(secret: &str) -> aws_lc_rs::hmac::Key {
    let label = aws_lc_rs::hmac::sign(&aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes()), WORKER_ENROLLMENT.as_bytes());
    aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, label.as_ref())
}

pub(crate) fn write_worker_enrollment(data: &Path, node: &str, lifetime: std::time::Duration, output: &Path) -> Result<()> {
    anyhow::ensure!(valid_node_name(node), "invalid worker name");
    anyhow::ensure!((30..=3600).contains(&lifetime.as_secs()), "worker enrollment lifetime must be between 30 seconds and one hour");
    let secret = super::server::read_private(&data.join("join-token"))?;
    let token = Token::parse(std::str::from_utf8(&secret)?)?;
    let ca = super::tls::stored_ca(data)?;
    let payload = WorkerEnrollment {
        node: node.to_owned(), expires: chrono::Utc::now().timestamp() + lifetime.as_secs() as i64, nonce: random_hex(16),
    };
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload)?);
    let signature = aws_lc_rs::hmac::sign(&worker_mac(&token.secret), encoded.as_bytes());
    let credential = format!("{WORKER_ENROLLMENT}.{encoded}.{}", hex::encode(signature.as_ref()));
    super::server::write_private(output, Token::format(Some(&ca), &credential).as_bytes())
}

fn worker_enrollment(api: &ApiState, presented: &str, node: &str) -> Option<WorkerEnrollment> {
    fn verify(secret: &str, presented: &str, node: &str) -> Option<WorkerEnrollment> {
        if presented.len() > 1250 { return None }
        let token = Token::parse(presented).ok()?;
        let (payload, signature) = token.secret.strip_prefix(WORKER_ENROLLMENT)?.strip_prefix('.')?.split_once('.')?;
        let signature = hex::decode(signature).ok()?;
        aws_lc_rs::hmac::verify(&worker_mac(secret), payload.as_bytes(), &signature).ok()?;
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload).ok()?;
        let enrollment: WorkerEnrollment = serde_json::from_slice(&decoded).ok()?;
        (enrollment.node == node && enrollment.expires > chrono::Utc::now().timestamp()
            && enrollment.nonce.len() == 32 && enrollment.nonce.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then_some(enrollment)
    }
    verify(api.join_secret(), presented, node)
}

fn consume_worker_enrollment(api: &ApiState, enrollment: &WorkerEnrollment) -> Result<(), ApiError> {
    use super::store::{ObjectKey, StoreError};
    use hyper::StatusCode;
    const GROUP: &str = "internal.litek8s.dev";
    const RESOURCE: &str = "workerenrollments";
    let key = ObjectKey::new(GROUP, RESOURCE, "", &enrollment.nonce);
    let now = chrono::Utc::now().timestamp();
    if enrollment.expires <= now {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "worker enrollment token has expired"));
    }
    // The replay marker is independent of the Node and its password record.
    // Deleting or replacing either must not make an enrollment usable again.
    match api.store().create(key, json!({"metadata": {}, "expires": enrollment.expires})) {
        Ok(_) => Ok(()),
        Err(StoreError::AlreadyExists) => Err(ApiError::new(StatusCode::CONFLICT, "Conflict", "worker enrollment token has already been used")),
        Err(_) => Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "could not record worker enrollment")),
    }
}

/// Which of the cluster's secrets a presented token carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// The join token: servers, nodes, `system:masters`.
    Join,
    /// The agent token: joining nodes only.
    Agent,
    /// A securely enrolled worker presents its private per-node password.
    WorkerPassword,
}

/// What `presented` (a token, or its bare secret) is to `api`'s cluster.
pub(crate) fn token_kind(api: &ApiState, presented: &str) -> Option<TokenKind> {
    let secret = Token::parse(presented).map(|t| t.secret).unwrap_or_default();
    if secret.is_empty() {
        return None;
    }
    if secret == WORKER_PASSWORD {
        return Some(TokenKind::WorkerPassword);
    }
    if constant_time_eq(secret.as_bytes(), api.join_secret().as_bytes()) {
        return Some(TokenKind::Join);
    }
    constant_time_eq(secret.as_bytes(), agent_secret(api.join_secret()).as_bytes()).then_some(TokenKind::Agent)
}

pub fn sha256_hex(data: &str) -> String {
    hex::encode(Sha256::digest(data.as_bytes()))
}

fn random_hex(bytes: usize) -> String {
    use rand_core::RngCore;
    let mut buf = vec![0u8; bytes];
    rand_core::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Read a secret kept in `path`, or make one (0600).
fn load_or_create(path: &Path, bytes: usize) -> Result<String> {
    match super::server::read_private(path) {
        Ok(existing) => {
            let existing = String::from_utf8(existing)?.trim().to_string();
            if !existing.is_empty() {
                return Ok(existing);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    }
    let fresh = random_hex(bytes);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    super::server::write_private(path, fresh.as_bytes())?;
    Ok(fresh)
}

/// The server's join secret: `explicit`, else the stored one, else a new
/// one (kept in the data directory when there is one).
pub fn server_secret(data_dir: Option<&Path>, explicit: Option<&str>) -> Result<String> {
    if let Some(token) = explicit {
        return Ok(Token::parse(token)?.secret);
    }
    match data_dir {
        // The file holds the whole token once the server has written it.
        Some(dir) => Ok(Token::parse(&load_or_create(&dir.join("join-token"), 16)?)?.secret),
        None => Ok(random_hex(16)),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn bearer(req_auth: &str) -> &str {
    req_auth.strip_prefix("Bearer ").or_else(|| req_auth.strip_prefix("bearer "))
        .map(str::trim).or_else(|| super::authn::bearer_token(req_auth)).unwrap_or_default()
}

pub(super) fn is_worker_password_authorization(api: &ApiState, authorization: &str) -> bool {
    super::authn::bearer_token(authorization).is_some_and(|token| token_kind(api, token) == Some(TokenKind::WorkerPassword))
}

#[derive(Debug)]
enum EnrollmentTarget {
    Pending(String),
    Existing(String),
}

#[derive(Debug)]
struct NodeEnrollment {
    target: EnrollmentTarget,
    credential: RevisionGuard,
}

/// Check enrollment credentials for `node` and capture the write authority.
fn authorize(api: &ApiState, authorization: &str, node: &str, password: &str) -> Result<(bool, NodeEnrollment), ApiError> {
    use hyper::StatusCode;
    let presented = bearer(authorization);
    let kind = token_kind(api, presented);
    if kind == Some(TokenKind::WorkerPassword) {
        let invalid = || ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "worker credential no longer matches its Node");
        if !valid_node_name(node) || password.len() < 16 {
            return Err(invalid());
        }
        let key = worker_credential_key(node);
        let (current, secret) = api.store().event_pair(&ObjectKey::new("", "nodes", "", node), &key);
        let (_, current) = current.filter(|(_, node)| !util::is_deleting(node)).ok_or_else(invalid)?;
        let uid = util::uid(&current);
        let (rv, _) = secret.filter(|(_, secret)| scoped_password_matches(secret, password, &uid)).ok_or_else(invalid)?;
        return Ok((true, NodeEnrollment { target: EnrollmentTarget::Existing(uid), credential: RevisionGuard { key, rv } }));
    }
    let enrollment = worker_enrollment(api, presented, node);
    if kind.is_none() && enrollment.is_none() {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "invalid join token"));
    }
    if !valid_node_name(node) {
        return Err(ApiError::bad_request(format!("invalid node name {node:?}")));
    }
    if password.len() < 16 {
        return Err(ApiError::bad_request("missing node password"));
    }
    if let Some(enrollment) = &enrollment {
        consume_worker_enrollment(api, enrollment)?;
    }
    let pending = check_node_password(api, node, password)
        .map_err(|message| ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message))?;
    Ok((enrollment.is_some(), pending))
}

/// Connections use the credential of an enrolled Node and retain its UID.
pub(crate) fn authorize_connection(api: &ApiState, authorization: &str, node: &str, password: &str) -> Result<(String, u64), ApiError> {
    use hyper::StatusCode;
    let kind = if is_worker_password_authorization(api, authorization) {
        Some(TokenKind::WorkerPassword)
    } else {
        token_kind(api, bearer(authorization))
    };
    if kind.is_none() {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "invalid agent credential"));
    }
    if kind == Some(TokenKind::WorkerPassword) && !worker_password_matches(api, node, password) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "worker credential no longer matches its Node"));
    }
    let unauthorized = || ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "node must enroll before connecting");
    let uid = bind_node_password(api, node, password, false).ok_or_else(unauthorized)?;
    let node_key = super::store::ObjectKey::new("", "nodes", "", node);
    let (current, credential) = api.store().event_pair(&node_key, &worker_credential_key(node));
    let (_, current) = current.filter(|(_, object)| util::uid(object) == uid && !util::is_deleting(object))
        .ok_or_else(unauthorized)?;
    let (credential_revision, _) = credential.filter(|(_, secret)| {
        password_matches(secret, password, &util::uid(&current))
            && (kind != Some(TokenKind::WorkerPassword) || secret["metadata"]["annotations"][PASSWORD_AUTH] == "true")
    }).ok_or_else(unauthorized)?;
    Ok((uid, credential_revision))
}

/// Rotate the credential of this Node incarnation. The next credential is
/// accepted solely as confirmation when the same rotation already committed.
pub(super) fn renew_worker_password(
    api: &ApiState, authorization: &str, node: &str, current: &str, next: &str,
) -> Result<(), ApiError> {
    use hyper::StatusCode;
    let denied = || ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "worker credential no longer matches its Node");
    if token_kind(api, bearer(authorization)) != Some(TokenKind::WorkerPassword) || !valid_node_name(node) {
        return Err(denied());
    }
    if current.len() < 16 || next.len() != 48 || !next.bytes().all(|byte| byte.is_ascii_hexdigit()) || next == current {
        return Err(ApiError::bad_request("invalid next worker credential"));
    }
    let node_key = ObjectKey::new("", "nodes", "", node);
    let credential = worker_credential_key(node);
    for _ in 0..5 {
        let (node_record, stored) = api.store().event_pair(&node_key, &credential);
        let (node_rv, object) = node_record.filter(|(_, node)| !util::is_deleting(node)).ok_or_else(denied)?;
        let (rv, mut stored) = stored.ok_or_else(denied)?;
        let uid = util::uid(&object);
        if scoped_password_matches(&stored, next, &uid) {
            return Ok(());
        }
        if !scoped_password_matches(&stored, current, &uid) {
            return Err(denied());
        }
        stored["data"]["hash"] = json!(password_hash(next));
        match api.store().update_guarded(credential.clone(), stored, Some(rv), RevisionGuard { key: node_key.clone(), rv: node_rv }) {
            Ok(_) => return Ok(()),
            Err(StoreError::Conflict) => continue,
            Err(_) => return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "could not renew worker credential")),
        }
    }
    Err(ApiError::new(StatusCode::CONFLICT, "Conflict", "worker credential changed during renewal"))
}

pub(crate) fn worker_credential_key(node: &str) -> super::store::ObjectKey {
    super::store::ObjectKey::new("", "secrets", "kube-system", &format!("{node}{PASSWORD_SUFFIX}"))
}

pub(crate) fn is_worker_credential_key(key: &super::store::ObjectKey) -> bool {
    key.group.is_empty() && key.resource == "secrets" && key.namespace == "kube-system"
        && key.name.ends_with(PASSWORD_SUFFIX)
}

pub(super) fn is_worker_enrollment(presented: &str) -> bool {
    presented.starts_with(WORKER_ENROLLMENT) || presented.starts_with(TOKEN_PREFIX)
        && Token::parse(presented).is_ok_and(|token| token.secret.starts_with(WORKER_ENROLLMENT))
}

pub(super) fn valid_node_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
        && !name.starts_with(['-', '.'])
        && !name.ends_with(['-', '.'])
}

const PASSWORD_NODE_UID: &str = "litek8s.dev/node-password-node-uid";
const PASSWORD_AUTH: &str = "litek8s.dev/node-password-auth";
const ENROLLMENT_OWNER: &str = "litek8s.dev/enrollment-owner";

fn password_hash(password: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(password.as_bytes()))
}

fn password_matches(secret: &Value, password: &str, uid: &str) -> bool {
    secret["metadata"]["annotations"].get(PASSWORD_NODE_UID).is_none_or(|bound| bound.as_str() == Some(uid))
        && constant_time_eq(util::s(secret, "/data/hash").as_bytes(), password_hash(password).as_bytes())
}

fn scoped_password_matches(secret: &Value, password: &str, uid: &str) -> bool {
    password_matches(secret, password, uid) && secret["metadata"]["annotations"][PASSWORD_AUTH] == "true"
        && secret["metadata"]["annotations"][PASSWORD_NODE_UID] == uid
}

/// Verify the node and its password at a single committed store revision.
pub(crate) fn node_password_authority(api: &ApiState, node: &str, password: &str, scoped: bool) -> Option<(String, u64)> {
    if !valid_node_name(node) || password.len() < 16 {
        return None;
    }
    let node_key = ObjectKey::new("", "nodes", "", node);
    let (current, secret) = api.store().event_pair(&node_key, &worker_credential_key(node));
    let (_, current) = current.filter(|(_, node)| !util::is_deleting(node))?;
    let (revision, secret) = secret?;
    let uid = util::uid(&current);
    let matches = if scoped {
        scoped_password_matches(&secret, password, &uid)
    } else {
        password_matches(&secret, password, &uid) && enrollment_owns_node(&secret, &current)
    };
    matches.then_some((uid, revision))
}

pub(crate) fn worker_password_matches(api: &ApiState, node: &str, password: &str) -> bool {
    node_password_authority(api, node, password, true).is_some()
}

fn pending_owner(credential: &Value) -> Option<String> {
    (credential["metadata"]["annotations"][ENROLLMENT_OWNER] == "pending"
        && credential["metadata"]["annotations"].get(PASSWORD_NODE_UID).is_none())
        .then(|| util::uid(credential)).filter(|uid| !uid.is_empty())
}

fn enrollment_owns_node(credential: &Value, node: &Value) -> bool {
    pending_owner(credential).is_none_or(|owner| node["metadata"]["annotations"][ENROLLMENT_OWNER] == owner)
}

/// Record the Node incarnation on first enrollment or on the first
/// reconnect with a pre-upgrade credential. Both reads fence the write.
fn bind_node_password(api: &ApiState, node: &str, password: &str, scoped: bool) -> Option<String> {
    use super::store::{ObjectKey, RevisionGuard, StoreError};
    if !valid_node_name(node) || password.len() < 16 {
        return None;
    }
    let node_key = ObjectKey::new("", "nodes", "", node);
    let credential = ObjectKey::new("", "secrets", "kube-system", &format!("{node}{PASSWORD_SUFFIX}"));
    for _ in 0..5 {
        let current = api.store().get(&node_key).filter(|node| !util::is_deleting(node))?;
        let uid = util::uid(&current);
        let mut secret = api.store().get(&credential).filter(|secret|
            password_matches(secret, password, &uid) && enrollment_owns_node(secret, &current))?;
        if secret["metadata"]["annotations"].get(PASSWORD_NODE_UID).is_some()
            && (!scoped || secret["metadata"]["annotations"][PASSWORD_AUTH] == "true")
        {
            if api.store().get(&node_key).is_some_and(|latest| !util::is_deleting(&latest) && util::uid(&latest) == uid) {
                return Some(uid);
            }
            continue;
        }
        let expected = util::s(&secret, "/metadata/resourceVersion").parse().ok()?;
        let rv = util::s(&current, "/metadata/resourceVersion").parse().ok()?;
        secret["metadata"]["annotations"][PASSWORD_NODE_UID] = json!(uid);
        if scoped {
            secret["metadata"]["annotations"][PASSWORD_AUTH] = json!("true");
        }
        match api.store().update_guarded(credential.clone(), secret, Some(expected), RevisionGuard { key: node_key.clone(), rv }) {
            Ok(_) => return Some(uid),
            Err(StoreError::Conflict) => continue,
            Err(_) => return None,
        }
    }
    None
}

/// The first join of a node records its password; later ones must match,
/// unless the Node was deleted in between (the name is free again).
fn check_node_password(api: &ApiState, node: &str, password: &str) -> Result<NodeEnrollment, String> {
    let node_key = ObjectKey::new("", "nodes", "", node);
    let key = worker_credential_key(node);
    for _ in 0..5 {
        let (current, stored) = api.store().event_pair(&node_key, &key);
        if let Some((rv, secret)) = stored {
            if let Some((_, current)) = current {
                let uid = util::uid(&current);
                if !util::is_deleting(&current) && password_matches(&secret, password, &uid) && enrollment_owns_node(&secret, &current) {
                    return Ok(NodeEnrollment { target: EnrollmentTarget::Existing(uid), credential: RevisionGuard { key, rv } });
                }
                return Err(format!("node {node} is already enrolled or terminating"));
            }
            if let Some(owner) = pending_owner(&secret).filter(|_| password_matches(&secret, password, "")) {
                return Ok(NodeEnrollment { target: EnrollmentTarget::Pending(owner), credential: RevisionGuard { key, rv } });
            }
            let mut remove = Mutation::new(MutationKind::Delete, key.clone(), None, Some(rv)).map_err(|error| format!("{error:?}"))?;
            // A worker may have finished creating the Node since this read.
            remove.absent = Some(node_key.clone());
            match api.store().commit_mutation(remove) {
                Ok(_) | Err(StoreError::NotFound | StoreError::Conflict) => continue,
                Err(error) => return Err(format!("cannot replace the old node enrollment: {error:?}")),
            }
        }
        if current.is_some() {
            return Err(format!("node {node} already exists without an enrollment credential"));
        }
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": key.name, "namespace": "kube-system", "labels": {"litek8s.dev/node-password": node},
                "annotations": {ENROLLMENT_OWNER: "pending"}},
            "type": "litek8s.dev/node-password",
            "data": {"hash": password_hash(password)},
        });
        match api.create_object("", "secrets", Some("kube-system"), secret) {
            Ok(secret) => {
                let owner = pending_owner(&secret).ok_or("missing pending enrollment identity")?;
                let rv = resource_version(&secret).ok_or("missing node password revision")?;
                return Ok(NodeEnrollment { target: EnrollmentTarget::Pending(owner), credential: RevisionGuard { key, rv } });
            }
            Err(e) if e.is_already_exists() => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("node enrollment changed concurrently".into())
}

/// Allocate both node blocks together, preserving the original primary CIDR.
pub(crate) fn allocate_pod_cidr(api: &ApiState, node: &str, requested: Option<&str>, provided_node_ip: Option<std::net::IpAddr>) -> Result<String, ApiError> {
    let annotation = provided_node_ip_annotation(provided_node_ip, None);
    allocate_pod_cidrs(api, node, requested, None, annotation.as_deref()).map(|mut cidrs| cidrs.remove(0))
}

pub(crate) fn allocate_pod_cidrs(
    api: &ApiState,
    node: &str,
    requested: Option<&str>,
    requested_v6: Option<&str>,
    provided_node_ip: Option<&str>,
) -> Result<Vec<String>, ApiError> {
    allocate_pod_cidrs_for_enrollment(api, node, requested, requested_v6, provided_node_ip, None)
}

fn allocate_pod_cidrs_for_enrollment(
    api: &ApiState, node: &str, requested: Option<&str>, requested_v6: Option<&str>, provided_node_ip: Option<&str>,
    enrollment: Option<&NodeEnrollment>,
) -> Result<Vec<String>, ApiError> {
    let _guard = api.join_lock().lock().unwrap();
    let net = api.cluster_network();
    let existing = api.get_object("", "nodes", "", node);
    let fence = if let Some(enrollment) = enrollment {
        let authorized = match (&enrollment.target, &existing) {
            (EnrollmentTarget::Pending(_), None) => true,
            (EnrollmentTarget::Pending(owner), Some(current)) => !util::is_deleting(current)
                && current["metadata"]["annotations"][ENROLLMENT_OWNER] == *owner,
            (EnrollmentTarget::Existing(uid), Some(current)) => !util::is_deleting(current) && util::uid(current) == *uid,
            (EnrollmentTarget::Existing(_), None) => false,
        };
        if !authorized || api.store().resource_version_of(&enrollment.credential.key) != Some(enrollment.credential.rv) {
            return Err(ApiError::new(hyper::StatusCode::CONFLICT, "Conflict", "node enrollment changed"));
        }
        CommitFence { guard: Some(enrollment.credential.clone()), ..Default::default() }
    } else {
        CommitFence::default()
    };
    let external_cloud = api.integrations().cloud_provider == crate::integrations::CloudProvider::External;
    let (nodes, _) = api.store().list("", "nodes", None);
    let cidrs_of = |n: &Value| -> Vec<Cidr> {
        n.pointer("/spec/podCIDRs").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|c| c.as_str()?.parse().ok())
            .chain(n.pointer("/spec/podCIDR").and_then(Value::as_str).and_then(|c| c.parse().ok()))
            .collect()
    };
    let used: Vec<Cidr> = nodes.iter().filter(|n| util::name(n) != node).flat_map(cidrs_of).collect();
    let current = existing.as_ref().map(cidrs_of).unwrap_or_default();
    let ranges = std::iter::once((net.cluster_cidr.as_str(), net.node_mask, requested))
        .chain(net.cluster_cidr_v6.as_deref().map(|v6| (v6, net.node_mask_v6, requested_v6)));
    let mut cidrs = Vec::new();
    for (range, mask, preferred) in ranges {
        let range: Cidr = range.parse().map_err(|e| ApiError::bad_request(format!("{e}")))?;
        let mask = mask.max(range.prefix);
        let usable = |block: &Cidr| {
            block.prefix == mask && range.contains(block.at(0).unwrap()) && !used.iter().any(|other| {
                other.contains(block.at(0).unwrap()) || block.contains(other.at(0).unwrap())
            })
        };
        let block = if let Some(block) = current.iter().find(|c| c.family == range.family) {
            if !usable(block) {
                return Err(ApiError::bad_request(format!("node {node} already has incompatible Pod CIDR {block}")));
            }
            *block
        } else {
            preferred.and_then(|c| c.parse().ok()).filter(usable)
                .or_else(|| (0..=used.len() as u128).map_while(|i| range.block(mask, i)).find(usable))
                .ok_or_else(|| ApiError::new(hyper::StatusCode::CONFLICT, "Conflict", format!("no free /{mask} left in {range}")))?
        };
        cidrs.push(block.to_string());
    }
    let pod_cidrs = json!(cidrs);
    match existing {
        Some(mut obj) => {
            let cidrs_changed = obj["spec"]["podCIDRs"] != pod_cidrs || obj["spec"]["podCIDR"] != cidrs[0];
            if cidrs_changed {
                obj["spec"]["podCIDR"] = json!(cidrs[0]);
                obj["spec"]["podCIDRs"] = pod_cidrs;
            }
            let provided_changed = external_cloud && cloud_uninitialized(&obj)
                && advertise_provided_node_ip(&mut obj, provided_node_ip);
            if cidrs_changed || provided_changed {
                api.update_object_fenced("", "nodes", obj, fence)?;
            }
        }
        None => {
            let mut obj = json!({
                "apiVersion": "v1",
                "kind": "Node",
                "metadata": {"name": node, "labels": {"kubernetes.io/hostname": node}},
                "spec": {"podCIDR": cidrs[0], "podCIDRs": pod_cidrs},
            });
            if let Some(NodeEnrollment { target: EnrollmentTarget::Pending(owner), .. }) = enrollment {
                obj["metadata"]["annotations"][ENROLLMENT_OWNER] = json!(owner);
            }
            create_agent_node(api, obj, provided_node_ip, fence)?;
        }
    }
    Ok(cidrs)
}

const CLOUD_UNINITIALIZED: &str = "node.cloudprovider.kubernetes.io/uninitialized";
pub(crate) const PROVIDED_NODE_IP: &str = "alpha.kubernetes.io/provided-node-ip";

pub(crate) fn cloud_uninitialized(node: &Value) -> bool {
    node["spec"]["taints"].as_array().is_some_and(|taints| {
        taints.iter().any(|taint| taint["key"] == CLOUD_UNINITIALIZED && taint["effect"] == "NoSchedule")
    })
}

/// Kubernetes v1.33's CCM accepts one explicit address or a comma-separated
/// pair of concrete addresses in different families, primary address first.
pub(crate) fn provided_node_ip_annotation(primary: Option<std::net::IpAddr>, ipv6: Option<std::net::Ipv6Addr>) -> Option<String> {
    let primary = primary.map(|ip| ip.to_canonical()).filter(|ip| !ip.is_unspecified());
    let ipv6 = ipv6.filter(|ip| !ip.is_unspecified() && ip.to_ipv4_mapped().is_none());
    match (primary, ipv6) {
        (Some(std::net::IpAddr::V4(ipv4)), Some(ipv6)) => Some(format!("{ipv4},{ipv6}")),
        (Some(ip), _) => Some(ip.to_string()),
        (None, ipv6) => ipv6.map(|ip| ip.to_string()),
    }
}

/// Check a hint from Hello before letting it through to a newly registered Node.
pub(crate) fn valid_provided_node_ip_annotation(annotation: &str) -> bool {
    let parse = |ip: &str| ip.parse::<std::net::IpAddr>().ok().map(|ip| ip.to_canonical()).filter(|ip| !ip.is_unspecified());
    if let Some((first, second)) = annotation.split_once(',') {
        parse(first).zip(parse(second)).is_some_and(|(first, second)| first.is_ipv4() != second.is_ipv4())
    } else {
        parse(annotation).is_some()
    }
}

pub(crate) fn advertise_provided_node_ip(node: &mut Value, address: Option<&str>) -> bool {
    let Some(address) = address else { return false };
    if node["metadata"]["annotations"][PROVIDED_NODE_IP] == address {
        return false;
    }
    node["metadata"]["annotations"][PROVIDED_NODE_IP] = json!(address);
    true
}

/// Apply external cloud bootstrap metadata on first registration.
pub(crate) fn create_agent_node(api: &ApiState, mut node: Value, ip: Option<&str>, fence: CommitFence) -> Result<Value, ApiError> {
    if api.integrations().cloud_provider == crate::integrations::CloudProvider::External {
        if !cloud_uninitialized(&node) {
            if !node["spec"]["taints"].is_array() {
                node["spec"]["taints"] = json!([]);
            }
            node["spec"]["taints"].as_array_mut().unwrap().push(json!({
                "key": CLOUD_UNINITIALIZED, "value": "true", "effect": "NoSchedule",
            }));
        }
        advertise_provided_node_ip(&mut node, ip);
    }
    api.create_object_fenced("", "nodes", None, node, None, fence)
}

/// Label the API server's own node as the control plane (as k3s does), so
/// tools that keep workloads or disruption tests off it can tell.
pub(crate) fn mark_control_plane(api: &ApiState, node: &str) {
    // The node lifecycle controller may write the Node meanwhile (HA).
    for attempt in 0..5 {
        let Some(mut obj) = api.get_object("", "nodes", "", node) else { return };
        if util::labels_of(&obj).contains_key(CONTROL_PLANE_LABEL) {
            return;
        }
        if !obj["metadata"]["labels"].is_object() {
            obj["metadata"]["labels"] = json!({});
        }
        obj["metadata"]["labels"][CONTROL_PLANE_LABEL] = json!("true");
        match api.update_object("", "nodes", obj) {
            Ok(_) => return,
            Err(e) if e.is_conflict() && attempt < 4 => continue,
            Err(e) => return eprintln!("apiserver: could not label node {node} as control plane: {e}"),
        }
    }
}

pub const CONTROL_PLANE_LABEL: &str = "node-role.kubernetes.io/control-plane";

/// What a joining node learns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JoinResponse {
    #[serde(default)]
    pub(crate) compatibility: crate::compatibility::Reader,
    pub pod_cidr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_cidr_v6: Option<String>,
    pub cluster_cidr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_cidr_v6: Option<String>,
    pub service_cidr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_cidr_v6: Option<String>,
    /// Every API server (`host:port`) of an HA control plane: the agent
    /// fails over between them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<String>,
    /// Omitted by agents and servers using the original built-in profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_profile: Option<String>,
    #[serde(default, skip_serializing_if = "super::agent::ServiceDataplane::is_builtin")]
    pub service_dataplane: super::agent::ServiceDataplane,
    #[serde(default, skip_serializing_if = "crate::integrations::PodRoutesOwner::is_bundled")]
    pub pod_routes_owner: crate::integrations::PodRoutesOwner,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_password_auth: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_password_renewal: bool,
}

/// Header of the agent connection's answer listing the API servers.
pub const SERVERS_HEADER: &str = "x-litek8s-servers";
pub(crate) const RELEASE_HEADER: &str = "x-litek8s-release";

/// The API servers agents may use (HA), as `host:port`.
pub(crate) fn server_list(api: &ApiState) -> Vec<String> {
    api.ha().map(|c| c.status().servers.into_iter().filter(|s| s.voter).map(|s| s.addr).collect()).unwrap_or_default()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinRequest {
    #[serde(default)]
    compatibility: crate::compatibility::Reader,
    node: String,
    #[serde(default, alias = "podCIDR")]
    pod_cidr: Option<String>,
    #[serde(default)]
    pod_cidr_v6: Option<String>,
    #[serde(default)]
    dual_stack: bool,
    #[serde(default)]
    network_profile: Option<String>,
    #[serde(default)]
    service_dataplane: super::agent::ServiceDataplane,
    #[serde(rename = "providedNodeIP", default)]
    provided_node_ip: Option<std::net::IpAddr>,
    #[serde(rename = "providedNodeIPv6", default)]
    provided_node_ip_v6: Option<std::net::Ipv6Addr>,
}

/// `POST /apis/agent.litek8s.dev/v1/join`.
pub(crate) fn handle_join(api: &ApiState, authorization: &str, password: &str, body: &[u8]) -> Result<Value, ApiError> {
    let request: JoinRequest = serde_json::from_slice(body).map_err(|e| ApiError::bad_request(format!("invalid join request: {e}")))?;
    request.compatibility.negotiate().map_err(|e| ApiError::bad_request(e.to_string()))?;
    let dual_stack = api.cluster_network().cluster_cidr_v6.is_some();
    if request.dual_stack != dual_stack {
        return Err(ApiError::bad_request("agent and server disagree on dual-stack mode"));
    }
    let network_profile = api.node_integrations.network_profile();
    let desired = request.network_profile.as_deref().unwrap_or(super::agent::DEFAULT_NETWORK_PROFILE);
    if desired != network_profile {
        return Err(ApiError::bad_request(format!("agent Pod network profile {desired} does not match cluster profile {network_profile}")));
    }
    let service_dataplane = api.node_integrations.service_dataplane;
    if request.service_dataplane != service_dataplane {
        return Err(ApiError::bad_request(format!("agent Service dataplane {} does not match cluster dataplane {}", request.service_dataplane.name(), service_dataplane.name())));
    }
    let (scoped, enrollment) = authorize(api, authorization, &request.node, password)?;
    let provided_node_ip = provided_node_ip_annotation(request.provided_node_ip, request.provided_node_ip_v6);
    let cidrs = allocate_pod_cidrs_for_enrollment(api, &request.node, request.pod_cidr.as_deref(),
        request.pod_cidr_v6.as_deref(), provided_node_ip.as_deref(), Some(&enrollment))?;
    if bind_node_password(api, &request.node, password, scoped).is_none() {
        return Err(ApiError::new(hyper::StatusCode::FORBIDDEN, "Forbidden", "unable to pin the enrolled Node identity"));
    }
    eprintln!("apiserver: node {} joined (Pod CIDRs {})", request.node, cidrs.join(", "));
    let response = JoinResponse {
        compatibility: crate::compatibility::Reader::local(),
        pod_cidr: cidrs[0].clone(),
        pod_cidr_v6: cidrs.get(1).cloned(),
        cluster_cidr: api.cluster_network().cluster_cidr.clone(),
        cluster_cidr_v6: api.cluster_network().cluster_cidr_v6.clone(),
        service_cidr: SERVICE_CIDR.into(),
        service_cidr_v6: api.cluster_network().service_cidr_v6.clone(),
        servers: server_list(api),
        network_profile: (network_profile != super::agent::DEFAULT_NETWORK_PROFILE).then_some(network_profile),
        service_dataplane,
        pod_routes_owner: api.integrations().pod_routes_owner,
        worker_password_auth: scoped,
        worker_password_renewal: scoped,
    };
    Ok(serde_json::to_value(response).unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Agent side

/// How an agent reaches and authenticates to the API server.
pub struct Client {
    https: bool,
    /// host:port of the server in use.
    authority: String,
    /// Every server known (HA): the one given, then those servers listed.
    servers: Vec<String>,
    token: Token,
    pub node: String,
    password: String,
    worker_password_auth: bool,
    worker_password_renewal: bool,
    tls: Option<Arc<rustls::ClientConfig>>,
    dir: PathBuf,
}

/// A byte stream to the server, plain or TLS.
pub trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

/// Verifies the server against the pinned CA. The certificate is checked
/// for one of the names it is always issued for, not the address dialed:
/// nodes join by IP and the serving certificate does not list every one.
#[derive(Debug)]
struct PinnedCa(Arc<rustls::client::WebPkiServerVerifier>);

impl rustls::client::danger::ServerCertVerifier for PinnedCa {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let name = rustls::pki_types::ServerName::try_from("kubernetes.default.svc").expect("valid name");
        self.0.verify_server_cert(end_entity, intermediates, &name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// Accepts any certificate: only for fetching the CA, which is then
/// checked against the token's hash.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn client_config(verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>) -> Result<Arc<rustls::ClientConfig>> {
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

fn pem_certificates(pem: &str) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in pem.lines() {
        let line = line.trim();
        if line.starts_with("-----BEGIN CERTIFICATE") {
            current = Some(String::new());
        } else if line.starts_with("-----END CERTIFICATE") {
            if let Some(body) = current.take() {
                if let Ok(der) = b64.decode(body) {
                    out.push(rustls::pki_types::CertificateDer::from(der));
                }
            }
        } else if let Some(body) = current.as_mut() {
            body.push_str(line);
        }
    }
    out
}

impl Client {
    /// `dir` keeps the node password, the server CA and the join result.
    pub fn new(server: &str, token: &str, node: &str, dir: &Path) -> Result<Self> {
        let server = server.trim_end_matches('/');
        let (https, authority) = if let Some(rest) = server.strip_prefix("https://") {
            (true, rest)
        } else if server.starts_with("http://") {
            bail!("agent enrollment and connection require HTTPS");
        } else {
            (true, server)
        };
        let authority = if authority.contains(':') { authority.to_string() } else { format!("{authority}:6443") };
        std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
        let mut servers = vec![authority.clone()];
        let saved: Vec<String> = std::fs::read(dir.join("servers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for s in saved {
            if !servers.contains(&s) {
                servers.push(s);
            }
        }
        let token = Token::parse(token)?;
        let worker_password_auth = token.secret.starts_with(WORKER_ENROLLMENT)
            && std::fs::read_to_string(dir.join("worker-auth")).is_ok_and(|saved| saved == node);
        let worker_password_renewal = worker_password_auth
            && std::fs::read_to_string(dir.join("worker-renewal")).is_ok_and(|saved| saved == node);
        Ok(Self {
            https,
            authority,
            servers,
            token,
            node: node.to_string(),
            password: load_or_create(&dir.join("node-password"), 24)?,
            worker_password_auth,
            worker_password_renewal,
            tls: None,
            dir: dir.to_path_buf(),
        })
    }

    /// Learn the cluster's servers (kept for restarts).
    pub fn set_servers(&mut self, list: &[String]) {
        let mut changed = false;
        for s in list {
            if !s.is_empty() && !self.servers.contains(s) {
                self.servers.push(s.clone());
                changed = true;
            }
        }
        if changed {
            let _ = std::fs::write(self.dir.join("servers.json"), serde_json::to_vec(&self.servers[1..]).unwrap_or_default());
        }
    }

    /// Move on to the next known server.
    pub fn next_server(&mut self) {
        if self.servers.len() > 1 {
            let i = self.servers.iter().position(|s| *s == self.authority).map_or(0, |i| (i + 1) % self.servers.len());
            self.authority = self.servers[i].clone();
            eprintln!("node-agent: trying API server {}", self.authority);
        }
    }

    pub fn server_count(&self) -> usize {
        self.servers.len()
    }

    /// Whether the server in use answers `/readyz` (an HA server cut off
    /// from the others does not).
    pub async fn ready(&mut self) -> bool {
        let probe = async {
            self.ensure_tls().await?;
            let io = self.dial(self.tls.as_ref()).await?;
            let (status, _) = request(io, &self.authority, "GET", "/readyz", &[], Vec::new()).await?;
            Ok::<bool, anyhow::Error>(status == 200)
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), probe).await.ok().and_then(|r| r.ok()).unwrap_or(false)
    }

    /// GET `path` from the server in use, as this node.
    pub async fn get(&mut self, path: &str) -> Result<(u16, Vec<u8>)> {
        self.ensure_tls().await?;
        let io = self.dial(self.tls.as_ref()).await?;
        request(io, &self.authority, "GET", path, &self.credentials(), Vec::new()).await
    }

    pub fn server_host(&self) -> &str {
        self.authority.rsplit_once(':').map(|(h, _)| h).unwrap_or(&self.authority).trim_matches(['[', ']'])
    }

    async fn dial(&self, tls: Option<&Arc<rustls::ClientConfig>>) -> Result<Box<dyn Io>> {
        let tcp = tokio::time::timeout(std::time::Duration::from_secs(10), tokio::net::TcpStream::connect(&self.authority))
            .await
            .with_context(|| format!("timed out connecting to {}", self.authority))??;
        let _ = tcp.set_nodelay(true);
        // Notice a peer that vanished (a sleeping laptop, a dead VM) on an
        // idle connection; the protocol's heartbeats cover the busy case.
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(std::time::Duration::from_secs(20))
            .with_interval(std::time::Duration::from_secs(5));
        let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&keepalive);
        if !self.https {
            return Ok(Box::new(tcp));
        }
        let config = tls.context("no TLS configuration")?;
        let name = rustls::pki_types::ServerName::try_from("kubernetes.default.svc")?;
        let stream = tokio_rustls::TlsConnector::from(config.clone())
            .connect(name, tcp)
            .await
            .with_context(|| format!("TLS handshake with {} failed", self.authority))?;
        Ok(Box::new(stream))
    }

    /// Trust the server: the CA saved on an earlier join, or the one it
    /// serves now, checked against the token's hash.
    async fn ensure_tls(&mut self) -> Result<()> {
        if !self.https || self.tls.is_some() {
            return Ok(());
        }
        let path = self.dir.join("server-ca.pem");
        let saved = std::fs::read_to_string(&path).ok().filter(|pem| self.token.ca_hash.as_ref().is_none_or(|h| *h == sha256_hex(pem)));
        let pem = match saved {
            Some(pem) => pem,
            None => {
                let pem = fetch_ca(&self.authority, &self.token).await?;
                super::server::write_private(&path, pem.as_bytes())?;
                pem
            }
        };
        self.tls = Some(pinned_client_config(&pem)?);
        Ok(())
    }

    fn credentials(&self) -> Vec<(&'static str, String)> {
        let bearer = if self.worker_password_auth { WORKER_PASSWORD } else { self.token.secret.as_str() };
        vec![("authorization", format!("Bearer {bearer}")), (PASSWORD_HEADER, self.password.clone()), (NODE_HEADER, self.node.clone())]
    }

    pub(crate) fn worker_password_renewal(&self) -> bool {
        self.worker_password_auth && self.worker_password_renewal
    }

    fn enable_password_renewal(&mut self) -> Result<()> {
        if self.worker_password_auth && !self.worker_password_renewal {
            super::server::write_private(&self.dir.join("worker-renewal"), self.node.as_bytes())?;
            self.worker_password_renewal = true;
        }
        Ok(())
    }

    async fn rotate_worker_password(&mut self, scheduled: bool) -> Result<bool> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::time::Duration;

        let pending = self.dir.join(NEXT_PASSWORD_FILE);
        if !self.worker_password_auth || scheduled && !self.worker_password_renewal() {
            return Ok(false);
        }
        let lock = std::fs::OpenOptions::new().create(true).read(true).write(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(self.dir.join("node-password.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let current = self.dir.join("node-password");
        let on_disk = String::from_utf8(super::server::read_private(&current)?)?;
        let changed = self.password != on_disk.trim();
        if changed {
            self.password = on_disk.trim().to_owned();
        }
        if !pending.exists() {
            let age = std::fs::metadata(&current)?.modified()?.elapsed().unwrap_or_default();
            if !scheduled || age < WORKER_PASSWORD_MAX_AGE {
                return Ok(changed);
            }
            let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
            file.write_all(random_hex(24).as_bytes())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&pending)?;
            std::fs::File::open(&self.dir)?.sync_all()?;
        }
        let next = String::from_utf8(super::server::read_private(&pending)?)?;
        let attempt = async {
            self.ensure_tls().await?;
            let mut headers = self.credentials();
            headers.push((NEXT_PASSWORD_HEADER, next.clone()));
            let (status, _) = request(self.dial(self.tls.as_ref()).await?, &self.authority, "POST",
                "/apis/agent.litek8s.dev/v1/renew", &headers, Vec::new()).await?;
            anyhow::ensure!(status == 204, "worker credential renewal returned HTTP {status}");
            Ok::<_, anyhow::Error>(())
        };
        let renewal = tokio::time::timeout(Duration::from_secs(8), attempt).await;
        if !matches!(renewal, Ok(Ok(()))) {
            // A server that predates renewal can still authenticate a
            // committed pending password after a lost reply or rollback.
            match tokio::time::timeout(Duration::from_secs(5), self.open_agent(Some(&next))).await {
                Ok(Ok(connection)) => drop(connection),
                _ => renewal??,
            }
        }
        let pending_file = std::fs::File::options().write(true).open(&pending)?;
        pending_file.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now()))?;
        pending_file.sync_all()?;
        std::fs::rename(&pending, &current)?;
        self.password = next;
        std::fs::File::open(&self.dir)?.sync_all()?;
        Ok(true)
    }

    pub(crate) async fn renew_worker_password_if_due(&mut self) -> Result<bool> {
        self.rotate_worker_password(true).await
    }

    /// Register with the server and learn the pod CIDR. Falls back to the
    /// result of an earlier join when the server is unreachable, so a node
    /// restarts without its control plane.
    pub async fn join(&mut self) -> Result<JoinResponse> {
        self.join_with_network(&super::agent::NodeIntegrationOptions::default(), None, None).await
    }

    pub async fn join_with_network(&mut self, options: &super::agent::NodeIntegrationOptions, provided_node_ip: Option<std::net::IpAddr>, provided_node_ip_v6: Option<std::net::Ipv6Addr>) -> Result<JoinResponse> {
        let dual_stack = provided_node_ip_v6.is_some();
        let saved_path = self.dir.join("join.json");
        let saved: Option<JoinResponse> = std::fs::read(&saved_path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let profile = options.network_profile();
        let attempt = async {
            if self.worker_password_auth && let Err(err) = self.rotate_worker_password(false).await {
                eprintln!("node-agent: unable to finish worker credential renewal: {err:#}");
            }
            self.ensure_tls().await?;
            let io = self.dial(self.tls.as_ref()).await?;
            let body = json!({"node": self.node, "podCidr": saved.as_ref().map(|s| s.pod_cidr.clone()),
                "compatibility": crate::compatibility::Reader::local(),
                "podCidrV6": saved.as_ref().and_then(|s| s.pod_cidr_v6.as_deref()),
                "dualStack": dual_stack,
                "providedNodeIP": provided_node_ip,
                "providedNodeIPv6": provided_node_ip_v6,
                "networkProfile": (profile != super::agent::DEFAULT_NETWORK_PROFILE).then_some(profile.as_str()),
                "serviceDataplane": options.service_dataplane});
            let mut headers = self.credentials();
            let request_body = serde_json::to_vec(&body)?;
            let (mut status, mut body) = request(io, &self.authority, "POST", "/apis/agent.litek8s.dev/v1/join", &headers, request_body.clone()).await?;
            if matches!(status, 401 | 409) && !self.worker_password_auth && self.token.secret.starts_with(WORKER_ENROLLMENT) {
                // The enrollment response may have been lost after the server committed.
                headers[0].1 = format!("Bearer {WORKER_PASSWORD}");
                let io = self.dial(self.tls.as_ref()).await?;
                (status, body) = request(io, &self.authority, "POST", "/apis/agent.litek8s.dev/v1/join", &headers, request_body).await?;
            }
            if status != 200 {
                let message = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string));
                bail!("join refused ({status}): {}", message.unwrap_or_else(|| String::from_utf8_lossy(&body).to_string()));
            }
            let response: JoinResponse = serde_json::from_slice(&body).context("join refused (invalid join response)")?;
            response.compatibility.negotiate().context("join refused (incompatible server)")?;
            Ok::<_, anyhow::Error>(response)
        };
        match attempt.await {
            Ok(response) => {
                if response.network_profile.as_deref().unwrap_or(super::agent::DEFAULT_NETWORK_PROFILE) != profile {
                    bail!("join refused (network profile): server does not support the selected Pod network profile");
                }
                if response.pod_cidr_v6.is_some() != dual_stack {
                    bail!("join refused (dual stack): agent and server disagree on dual-stack mode");
                }
                if response.service_dataplane != options.service_dataplane {
                    bail!("join refused (Service dataplane): server does not support the selected Service dataplane");
                }
                if response.worker_password_auth {
                    super::server::write_private(&self.dir.join("worker-auth"), self.node.as_bytes())?;
                    self.worker_password_auth = true;
                    if response.worker_password_renewal {
                        self.enable_password_renewal()?;
                    }
                }
                std::fs::write(&saved_path, serde_json::to_vec(&response)?)?;
                self.set_servers(&response.servers);
                Ok(response)
            }
            Err(e) => match saved {
                // A refusal is final; an unreachable server is not.
                Some(saved) if !format!("{e:#}").contains("refused (")
                    && saved.compatibility.negotiate().is_ok()
                    && saved.network_profile.as_deref().unwrap_or(super::agent::DEFAULT_NETWORK_PROFILE) == profile
                    && saved.service_dataplane == options.service_dataplane
                    && saved.pod_cidr_v6.is_some() == dual_stack => {
                    eprintln!("node-agent: join failed ({e:#}); using the pod CIDR from the last join");
                    Ok(saved)
                }
                _ => Err(e),
            },
        }
    }

    /// Open the agent connection: one HTTP request upgraded to the protocol.
    pub async fn connect(&mut self) -> Result<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>> {
        if self.worker_password_auth && let Err(err) = self.rotate_worker_password(false).await
        {
            eprintln!("node-agent: unable to finish worker credential renewal: {err:#}");
        }
        self.open_agent(None).await
    }

    async fn open_agent(&mut self, pending: Option<&str>) -> Result<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>> {
        use hyper::body::Bytes;
        self.ensure_tls().await?;
        let io = self.dial(self.tls.as_ref()).await?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io)).await?;
        tokio::spawn(async move {
            let _ = conn.with_upgrades().await;
        });
        let mut req = hyper::Request::builder()
            .uri(format!("/apis/agent.litek8s.dev/v1/connect?node={}", self.node))
            .header(hyper::header::HOST, &self.authority)
            .header(hyper::header::CONNECTION, "Upgrade")
            .header(RELEASE_HEADER, env!("CARGO_PKG_VERSION"))
            .header(hyper::header::UPGRADE, super::agent::protocol::PROTOCOL_VERSION);
        for (key, value) in self.credentials() {
            req = req.header(key, if key == PASSWORD_HEADER { pending.unwrap_or(&value) } else { &value });
        }
        let resp = sender.send_request(req.body(http_body_util::Empty::<Bytes>::new())?).await?;
        if resp.status() != hyper::StatusCode::SWITCHING_PROTOCOLS {
            use http_body_util::BodyExt;
            let status = resp.status();
            let body = resp.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
            bail!("server answered {status}: {}", String::from_utf8_lossy(&body).trim());
        }
        if let Some(release) = resp.headers().get(RELEASE_HEADER) {
            crate::compatibility::check_upgrade(release.to_str()?, env!("CARGO_PKG_VERSION"), crate::compatibility::FORMAT_VERSION)?;
        }
        if resp.headers().get(WORKER_RENEWAL_HEADER).is_some_and(|value| value == "true") {
            self.enable_password_renewal()?;
        }
        let servers: Vec<String> = resp
            .headers()
            .get(SERVERS_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        self.set_servers(&servers);
        let upgraded = hyper::upgrade::on(resp).await?;
        Ok(hyper_util::rt::TokioIo::new(upgraded))
    }
}

/// A TLS client configuration that trusts only the cluster CA `ca_pem`
/// (checked for the name every serving certificate carries).
pub(crate) fn pinned_client_config(ca_pem: &str) -> Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in pem_certificates(ca_pem) {
        roots.add(cert)?;
    }
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider()).build()?;
    client_config(Arc::new(PinnedCa(verifier)))
}

/// The name TLS clients check server certificates for.
pub(crate) const SERVER_NAME: &str = "kubernetes.default.svc";

/// Fetch the cluster CA from `authority` (`host:port`) and check it against
/// the token's hash.
pub(crate) async fn fetch_ca(authority: &str, token: &Token) -> Result<String> {
    anyhow::ensure!(token.ca_hash.is_some(), "use the CA-pinned join token printed by the server");
    tokio::time::timeout(std::time::Duration::from_secs(10), fetch_ca_inner(authority, token))
        .await.with_context(|| format!("timed out reading the CA from {authority}"))?
}

async fn fetch_ca_inner(authority: &str, token: &Token) -> Result<String> {
    let any = client_config(Arc::new(AnyCert(provider())))?;
    let tcp = tokio::time::timeout(std::time::Duration::from_secs(10), tokio::net::TcpStream::connect(authority))
        .await
        .with_context(|| format!("timed out connecting to {authority}"))??;
    let name = rustls::pki_types::ServerName::try_from(SERVER_NAME)?;
    let io = tokio_rustls::TlsConnector::from(any).connect(name, tcp).await?;
    let (status, body) = request(Box::new(io), authority, "GET", "/cacerts", &[], Vec::new()).await?;
    if status != 200 {
        bail!("GET /cacerts answered {status}");
    }
    let pem = String::from_utf8(body).context("CA is not text")?;
    match &token.ca_hash {
        Some(hash) if *hash != sha256_hex(&pem) => bail!("the server's CA does not match the join token (wrong server, or a man in the middle)"),
        _ => Ok(pem),
    }
}

pub(crate) async fn verified_get(
    authority: &str,
    path: &str,
    tls: Arc<rustls::ClientConfig>,
    server_name: &str,
) -> Result<(u16, Vec<u8>)> {
    let tcp = tokio::net::TcpStream::connect(authority).await?;
    let name = rustls::pki_types::ServerName::try_from(server_name.to_owned())?;
    let io = tokio_rustls::TlsConnector::from(tls).connect(name, tcp).await?;
    request(Box::new(io), authority, "GET", path, &[], Vec::new()).await
}

/// One HTTP/1.1 request on a fresh connection.
async fn request(io: Box<dyn Io>, authority: &str, method: &str, path: &str, headers: &[(&str, String)], body: Vec<u8>) -> Result<(u16, Vec<u8>)> {
    use http_body_util::BodyExt;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut req = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header(hyper::header::HOST, authority)
        .header(hyper::header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = sender.send_request(req.body(http_body_util::Full::new(hyper::body::Bytes::from(body)))?).await?;
    let status = resp.status().as_u16();
    let body = resp.into_body().collect().await?.to_bytes().to_vec();
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_worker_enrolls_and_then_uses_its_revocable_password() -> Result<()> {
        let root = tempfile::tempdir()?;
        let api = ApiState::open(Some(root.path()), "127.0.0.1:0".into(), false)?;
        let token_path = root.path().join("enrollment");
        write_worker_enrollment(root.path(), "worker-a", std::time::Duration::from_secs(300), &token_path)?;
        let token = std::fs::read_to_string(token_path)?;
        assert!(Token::parse(&token)?.ca_hash.is_some());
        assert_eq!(token_kind(&api, &token), None);
        let auth = format!("Bearer {token}");
        let password = "fixture-worker-password-unique";
        let join = |auth: &str, node: &str| handle_join(
            &api, auth, password, &serde_json::to_vec(&json!({"node": node})).unwrap(),
        );
        let incompatible = json!({"node":"worker-a","compatibility":{"release":"0.2.29","min":2,"max":2,"writer":2}});
        let failure = handle_join(&api, &auth, password, &serde_json::to_vec(&incompatible)?).unwrap_err();
        assert!(failure.message.contains("unsupported storage format"));
        assert!(api.store().get(&ObjectKey::new("", "nodes", "", "worker-a")).is_none());
        assert!(join(&auth, "worker-b").is_err());
        api.create_object("", "nodes", None, json!({"metadata": {"name": "local-control-plane"}}))
            .map_err(|error| anyhow::anyhow!(error.message))?;
        let legacy = format!("Bearer {}", api.agent_token());
        assert!(join(&legacy, "local-control-plane").is_err());
        assert!(authorize_connection(&api, &auth, "worker-a", password).is_err());
        let response = join(&auth, "worker-a").map_err(|error| anyhow::anyhow!(error.message))?;
        assert_eq!(response["workerPasswordAuth"], true);
        let worker = format!("Bearer {WORKER_PASSWORD}");
        assert!(authorize_connection(&api, &worker, "worker-a", password).is_ok());
        assert!(join(&worker, "worker-b").is_err());
        api.store().delete(&worker_credential_key("worker-a"), None).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        assert!(authorize_connection(&api, &worker, "worker-a", password).is_err());
        assert!(join(&worker, "worker-a").is_err());
        assert!(join(&auth, "worker-a").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn scoped_worker_recovers_when_its_renewal_reply_is_lost() -> Result<()> {
        let root = tempfile::tempdir()?;
        let worker_dir = root.path().join("worker");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let api = Arc::new(ApiState::open(Some(root.path()), addr.clone(), false)?);
        let server = tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let token_path = root.path().join("enrollment");
        write_worker_enrollment(root.path(), "w1", std::time::Duration::from_secs(300), &token_path)?;
        let token = std::fs::read_to_string(token_path)?;
        let mut client = Client::new(&addr, &token, "w1", &worker_dir)?;
        assert!(client.join().await?.worker_password_renewal);
        std::fs::remove_file(worker_dir.join("worker-renewal"))?;
        let mut client = Client::new(&addr, &token, "w1", &worker_dir)?;
        assert!(!client.worker_password_renewal());
        drop(client.connect().await?);
        assert!(client.worker_password_renewal());
        let current = client.password.clone();
        let next = random_hex(24);
        let auth = format!("Bearer {WORKER_PASSWORD}");
        let credential_revision = authorize_connection(&api, &auth, "w1", &current)
            .map_err(|error| anyhow::anyhow!(error.message))?.1;
        let mut headers = hyper::HeaderMap::new();
        headers.insert("authorization", format!("Bearer   {WORKER_PASSWORD}").parse()?);
        headers.insert(NODE_HEADER, "w1".parse()?);
        headers.insert(PASSWORD_HEADER, current.parse()?);
        let conn = super::super::authn::Conn { encrypted: true, ..Default::default() };
        let user = super::super::authn::authenticate(&api, &headers, &conn).await
            .map_err(anyhow::Error::msg)?.unwrap();
        assert!(super::super::authn::authenticate(&api, &headers, &Default::default()).await.is_err());
        let guard = super::super::node_authz::WatchGuard::open(&api, "w1", user.node_password.as_ref())
            .map_err(|error| anyhow::anyhow!(error.message))?;
        assert!(guard.valid(&api));
        assert!(renew_worker_password(&api, &auth, "other-node", &current, &next).is_err());
        let legacy = format!("Bearer {}", api.agent_token());
        assert!(renew_worker_password(&api, &legacy, "w1", &current, &next).is_err());

        // The worker has persisted its next credential and the server has
        // committed it. Recreate the client before it receives confirmation.
        super::super::server::write_private(&worker_dir.join(NEXT_PASSWORD_FILE), next.as_bytes())?;
        renew_worker_password(&api, &auth, "w1", &current, &next).map_err(|error| anyhow::anyhow!(error.message))?;
        assert!(!guard.valid(&api));
        drop(client);
        assert!(authorize_connection(&api, &auth, "w1", &current).is_err());
        let mut restarted = Client::new(&addr, &token, "w1", &worker_dir)?;
        assert_eq!(restarted.password, current);
        assert!(restarted.worker_password_renewal());
        restarted.join().await?;
        assert_eq!(restarted.password, next);
        assert_eq!(std::fs::read_to_string(worker_dir.join("node-password"))?, next);
        assert!(!worker_dir.join(NEXT_PASSWORD_FILE).exists());
        let renewed_revision = authorize_connection(&api, &auth, "w1", &next)
            .map_err(|error| anyhow::anyhow!(error.message))?.1;
        assert!(renewed_revision > credential_revision);
        assert!(!restarted.renew_worker_password_if_due().await?);
        let file = std::fs::File::options().write(true).open(worker_dir.join("node-password"))?;
        let past = std::time::SystemTime::now() - WORKER_PASSWORD_MAX_AGE - std::time::Duration::from_secs(1);
        file.set_times(std::fs::FileTimes::new().set_modified(past))?;
        assert!(restarted.renew_worker_password_if_due().await?);
        assert_ne!(restarted.password, next);
        assert!(authorize_connection(&api, &auth, "w1", &next).is_err());
        assert!(authorize_connection(&api, &auth, "w1", &restarted.password).is_ok());
        server.abort();
        Ok(())
    }

    #[test]
    fn tokens_roundtrip() {
        let token = Token::format(Some("pem"), "s3cret");
        assert_eq!(token, format!("K10{}::s3cret", sha256_hex("pem")));
        let parsed = Token::parse(&token).unwrap();
        assert_eq!(parsed, Token { ca_hash: Some(sha256_hex("pem")), secret: "s3cret".into() });
        assert_eq!(Token::parse("plain").unwrap(), Token { ca_hash: None, secret: "plain".into() });
        assert_eq!(Token::parse("K10::server:pw").unwrap().secret, "pw");
        assert_eq!(Token::parse("K10::node:pw").unwrap().secret, "pw");
        let agent = Token::format_agent(Some("pem"), "s3cret");
        assert_eq!(agent, format!("K10{}::node:{}", sha256_hex("pem"), agent_secret("s3cret")));
        assert_eq!(Token::parse(&agent).unwrap().secret, agent_secret("s3cret"));
        assert_ne!(agent_secret("s3cret"), agent_secret("other"));
        assert!(!agent_secret("s3cret").contains("s3cret"));
        assert!(Token::parse("K10abc::x").is_err());
        assert!(Token::parse("").is_err());
    }

    #[test]
    fn allocates_distinct_node_cidrs_and_keeps_them() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let a = allocate_pod_cidr(&api, "a", None, None).unwrap();
        let b = allocate_pod_cidr(&api, "b", Some("10.42.7.0/24"), None).unwrap();
        let c = allocate_pod_cidr(&api, "c", Some("10.42.7.0/24"), None).unwrap();
        let outside = allocate_pod_cidr(&api, "d", Some("192.168.0.0/24"), None).unwrap();
        assert_eq!((a.as_str(), b.as_str(), c.as_str(), outside.as_str()), ("10.42.0.0/24", "10.42.7.0/24", "10.42.1.0/24", "10.42.2.0/24"));
        assert_eq!(allocate_pod_cidr(&api, "a", Some("10.42.9.0/24"), None).unwrap(), a);
    }

    #[test]
    fn dual_stack_node_allocations_are_stable_and_commit_both_or_neither() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.network.cluster_cidr_v6 = Some("fd42:42:42::/63".into());
        let a = allocate_pod_cidrs(&api, "a", None, Some("fd42:42:42:1::/64"), None).unwrap();
        let b = allocate_pod_cidrs(&api, "b", None, Some("fd42:42:42:1::/64"), None).unwrap();
        assert_eq!(a, ["10.42.0.0/24", "fd42:42:42:1::/64"]);
        assert_eq!(b, ["10.42.1.0/24", "fd42:42:42::/64"]);
        let node = api.get_object("", "nodes", "", "a").unwrap();
        assert_eq!(node["spec"]["podCIDRs"], json!(a));
        assert_eq!(node["spec"]["podCIDR"], a[0]);
        assert_eq!(allocate_pod_cidrs(&api, "a", None, None, None).unwrap(), a);
        assert!(allocate_pod_cidrs(&api, "c", None, None, None).is_err());
        assert!(api.get_object("", "nodes", "", "c").is_none());
    }

    #[test]
    fn node_passwords_protect_names() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let auth = format!("Bearer {}", api.join_secret());
        assert!(authorize(&api, "Bearer wrong", "n1", "0123456789abcdef0123").is_err());
        handle_join(&api, &auth, "0123456789abcdef0123", br#"{"node":"n1"}"#).unwrap();
        authorize(&api, &auth, "n1", "0123456789abcdef0123").unwrap();
        let taken = authorize(&api, &auth, "n1", "another-password-0000").unwrap_err();
        assert_eq!(taken.code, hyper::StatusCode::FORBIDDEN);
        // Once the node is deleted, its name is free again.
        api.delete_named("", "nodes", "", "n1").unwrap();
        authorize(&api, &auth, "n1", "another-password-0000").unwrap();
        assert!(authorize(&api, &auth, "Bad_Name", "0123456789abcdef0123").is_err());
    }

    #[test]
    fn agent_tokens_join_nodes() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let agent = format!("Bearer {}", api.agent_token());
        assert_eq!(token_kind(&api, &api.join_token()), Some(TokenKind::Join));
        assert_eq!(token_kind(&api, &api.agent_token()), Some(TokenKind::Agent));
        assert_eq!(token_kind(&api, "K10::node:wrong"), None);
        let (_, pending) = authorize(&api, &agent, "n1", "0123456789abcdef0123").unwrap();
        // A node's password is its identity only once its own Node exists.
        assert!(!node_password_authority(&api, "n1", "0123456789abcdef0123", false).is_some());
        allocate_pod_cidrs_for_enrollment(&api, "n1", None, None, None, Some(&pending)).unwrap();
        assert!(node_password_authority(&api, "n1", "0123456789abcdef0123", false).is_some());
        assert!(!node_password_authority(&api, "n1", "another-password-0000", false).is_some());
        assert!(!node_password_authority(&api, "n2", "0123456789abcdef0123", false).is_some());
    }

    #[test]
    fn node_allocation_requires_the_current_enrollment() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let agent = format!("Bearer {}", api.agent_token());
        let password = "0123456789abcdef0123";
        let replacement = "fedcba9876543210fedc";
        let allocate = |enrollment| allocate_pod_cidrs_for_enrollment(&api, "n1", None, None, None, Some(enrollment));
        let (_, stale) = authorize(&api, &agent, "n1", password).unwrap();
        let (_, pending) = authorize(&api, &agent, "n1", replacement).unwrap();
        assert!(allocate(&stale).unwrap_err().is_conflict());
        assert!(api.get_object("", "nodes", "", "n1").is_none());
        allocate(&pending).unwrap();
        bind_node_password(&api, "n1", replacement, true).unwrap();

        let (_, enrolled) = authorize(&api, &format!("Bearer {WORKER_PASSWORD}"), "n1", replacement).unwrap();
        api.delete_named("", "nodes", "", "n1").unwrap();
        assert!(allocate(&enrolled).unwrap_err().is_conflict());
        assert!(api.get_object("", "nodes", "", "n1").is_none());
        handle_join(&api, &agent, password, br#"{"node":"n1"}"#).unwrap();
        assert!(node_password_authority(&api, "n1", password, false).is_some());
    }

    #[test]
    fn join_requires_the_selected_service_dataplane() {
        use super::super::agent::ServiceDataplane;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let auth = format!("Bearer {}", api.agent_token());
        let password = "0123456789abcdef0123";
        let legacy = br#"{"node":"legacy"}"#;
        let external = br#"{"node":"worker","serviceDataplane":"external"}"#;
        assert!(handle_join(&api, &auth, password, external).is_err());
        assert!(handle_join(&api, &auth, password, legacy).unwrap().get("serviceDataplane").is_none());

        api.node_integrations.service_dataplane = ServiceDataplane::External;
        let error = handle_join(&api, &auth, password, legacy).unwrap_err();
        assert_eq!(error.code, hyper::StatusCode::BAD_REQUEST);
        let joined = handle_join(&api, &auth, password, external).unwrap();
        assert_eq!(joined["serviceDataplane"], "external");
        assert!(joined.get("networkProfile").is_none());
    }

    #[test]
    fn reads_pem_certificates() {
        let pem = "-----BEGIN CERTIFICATE-----\nAAEC\nAw==\n-----END CERTIFICATE-----\n";
        let certs = pem_certificates(pem);
        assert_eq!(certs.len(), 1);
        assert_eq!(certs[0].as_ref(), &[0, 1, 2, 3]);
    }
}
