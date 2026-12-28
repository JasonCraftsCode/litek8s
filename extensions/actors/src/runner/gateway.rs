//! Request binding for a trusted synthetic Job. The projection terminates
//! at the bridge. Only a short-lived assertion can cross to the connector.
//! A plain Agentgateway JWT allow rule does not perform this handoff.
pub(crate) mod bridge;
use super::*;
pub use bridge::run;
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode,
};
use rusqlite::Connection;
use serde_json::json;

const CLUSTER: &str = "https://kubernetes.default.svc.cluster.local";
const GATEWAY: &str = "litek8s.dev/agentgateway";
const CONNECTOR: &str = "litek8s.dev/actors/inventory";

fn verification_key(key: &Value) -> Result<DecodingKey> {
    ensure!(
        key["alg"] == "ES256"
            && key["kty"] == "EC"
            && key["crv"] == "P-256"
            && key.get("d").is_none()
            && (key["use"].is_null() || key["use"] == "sig")
            && (key["key_ops"].is_null() || key["key_ops"] == json!(["verify"]))
            && ["x", "y"]
                .iter()
                .all(|field| key[field].as_str().is_some_and(|s| s.len() == 43)),
        "incompatible verification key"
    );
    Ok(DecodingKey::from_jwk(&serde_json::from_value(
        key.clone(),
    )?)?)
}

/// Use the same bounded parser at preflight and after each key rotation.
pub(crate) fn load_keys(path: &std::path::Path) -> Result<Value> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= 65536, "oversized signing key set");
    let keys = crate::api::parse_object(&buf)?;
    let list = keys["keys"]
        .as_array()
        .context("missing verification keys")?;
    ensure!(
        (1..=32).contains(&list.len()),
        "invalid number of verification keys"
    );
    let mut seen = std::collections::BTreeSet::new();
    for key in list {
        let kid = key["kid"].as_str().context("missing key id")?;
        ensure!(
            identifier(kid) && seen.insert(kid),
            "invalid or duplicate key id"
        );
        verification_key(key)?;
    }
    Ok(keys)
}

/// The caller supplies the enrolled tenant's key set, scoped separately for
/// the cluster, host verifier and gateway. No key lookup from JWT URLs.
pub(crate) fn signed(
    token: &str,
    keys: &Value,
    issuer: &str,
    audience: &str,
    now: i64,
    lifetime: i64,
) -> Result<Value> {
    ensure!(token.len() <= 16 * 1024, "oversized JWT");
    let header = decode_header(token)?;
    let kid = header
        .kid
        .as_deref()
        .filter(|s| identifier(s))
        .context("missing key id")?;
    ensure!(
        header.alg == Algorithm::ES256
            && header.jwk.is_none()
            && header.jku.is_none()
            && header.crit.is_none()
            && header.x5u.is_none()
            && header.x5c.is_none()
            && header.extras.is_empty(),
        "unsupported JWT header"
    );
    let mut matches = keys["keys"]
        .as_array()
        .context("invalid JWKS")?
        .iter()
        .filter(|v| v["kid"] == kid);
    let key = matches.next().context("unknown key id")?;
    ensure!(matches.next().is_none(), "ambiguous key");
    let key = verification_key(key)?;
    let mut validation = Validation::new(Algorithm::ES256);
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[audience]);
    validation.set_required_spec_claims(&["exp", "nbf", "iss", "aud"]);
    // Validate *all* times below using the same trusted clock as the lease.
    validation.validate_exp = false;
    validation.leeway = 0;
    let c = decode::<Value>(token, &key, &validation)?.claims;
    let iat = c["iat"].as_i64().context("missing issuance time")?;
    let nbf = c["nbf"].as_i64().context("missing validity start")?;
    let exp = c["exp"].as_i64().context("missing expiry")?;
    ensure!(
        c["iss"] == issuer
            && c["aud"] == json!([audience])
            && iat <= now
            && nbf <= now
            && iat <= nbf
            && now < exp
            && exp <= iat.saturating_add(lifetime),
        "invalid JWT audience or validity period"
    );
    Ok(c)
}

fn projected(a: &Assignment, token: &str, keys: &Value, now: i64) -> Result<i64> {
    let c = signed(token, keys, CLUSTER, AUDIENCE, now, 600)?;
    match_projection(a, &c)?;
    c["exp"].as_i64().context("missing expiry")
}

fn match_projection(a: &Assignment, c: &Value) -> Result<()> {
    let k = &c["kubernetes.io"];
    let p = &a.placement;
    let l = &c["litek8s.dev"];
    ensure!(
        c["sub"] == format!("system:serviceaccount:{}:{}", p.namespace, a.name())
            && k["namespace"] == p.namespace
            && k["serviceaccount"] == json!({"name":a.name(),"uid":a.account_uid})
            && a.job_uid.is_some()
            && a.account_uid.is_some()
            && k["pod"]["name"].as_str().is_some_and(identifier)
            && k["pod"]["uid"].as_str().is_some_and(identifier)
            && (a.pod_uid.is_none() || k["pod"] == json!({"name":a.pod_name,"uid":a.pod_uid}))
            && k["secret"].is_null()
            && (k["node"].is_null() || k["node"]["name"] == p.node)
            && l == &json!({"route":p.route,"run":a.run,"attempt":a.attempt,"jobUid":a.job_uid}),
        "projection does not match the live assignment"
    );
    Ok(())
}

const READINESS: &str = "litek8s.dev/actors/readiness";

/// This attestation is a read-only statement about a verified projected
/// token. Never forward the Job's bearer token beyond the gateway.
#[allow(clippy::too_many_arguments)]
pub fn attest(
    tenant: &str,
    placement: &Placement,
    attempt: &str,
    projection: &str,
    cluster_keys: &Value,
    signer: &EncodingKey,
    kid: &str,
    now: i64,
) -> Result<String> {
    let c = signed(projection, cluster_keys, CLUSTER, AUDIENCE, now, 600)?;
    let k = &c["kubernetes.io"];
    let l = &c["litek8s.dev"];
    ensure!(
        identifier(kid)
            && label(attempt)
            && l["attempt"] == attempt
            && l["route"] == placement.route
            && k["namespace"] == placement.namespace
            && k["secret"].is_null()
            && k["serviceaccount"]["name"] == format!("agent-{attempt}"),
        "invalid workload binding"
    );
    let exp = c["exp"]
        .as_i64()
        .context("missing expiry")?
        .min(now.saturating_add(MAX_LEASE));
    let claims = json!({"iss":GATEWAY,"aud":[READINESS],"iat":now,"nbf":now,"exp":exp,
        "tenant":tenant,"clusterUid":placement.cluster_uid,"namespaceUid":placement.namespace_uid,
        "sub":c["sub"],"kubernetes.io":k,"litek8s.dev":l});
    let mut h = Header::new(Algorithm::ES256);
    h.kid = Some(kid.into());
    Ok(encode(&h, &claims, signer)?)
}

/// The gateway cannot select the Pod. While waiting for independent
/// verification return no assignment and permit only this status read.
pub fn readiness(
    db: &Connection,
    tenant: &str,
    attempt: &str,
    projection: &str,
    gateway_keys: &Value,
    now: i64,
) -> Result<Option<Assignment>> {
    let c = signed(projection, gateway_keys, GATEWAY, READINESS, now, MAX_LEASE)?;
    ensure!(
        c["tenant"] == tenant && c["litek8s.dev"]["attempt"] == attempt,
        "wrong attempt"
    );
    let a = queue::load(db, tenant, attempt)?;
    ensure!(
        a.placement.cluster_uid == c["clusterUid"]
            && a.placement.namespace_uid == c["namespaceUid"]
            && matches!(a.phase, Phase::Starting | Phase::Ready)
            && a.deadline > now,
        "inactive attempt"
    );
    match_projection(&a, &c)?;
    Ok(a.is_ready(now).then_some(a))
}

fn request(a: &Assignment, method: &str, body: &Value) -> Result<String> {
    let input = body.as_object().context("expected inventory request")?;
    ensure!(
        method == "POST"
            && input
                .keys()
                .all(|key| matches!(key.as_str(), "proposal" | "attempt" | "operationId"))
            && body["attempt"] == a.attempt
            && body["proposal"].is_object()
            && input
                .get("operationId")
                .is_none_or(|id| id.as_str().is_some_and(identifier)),
        "invalid inventory request"
    );
    digest(
        &json!({"route":a.placement.route,"method":method,"path":"/v1alpha1/operations","body":body}),
    )
}

/// Call only inside the authenticated gateway after resolving the assigned
/// cluster's pinned key set, validating the route and discarding user headers.
#[allow(clippy::too_many_arguments)]
pub fn sign(
    a: &Assignment,
    projection: &str,
    cluster_keys: &Value,
    signer: &EncodingKey,
    kid: &str,
    method: &str,
    body: &Value,
    now: i64,
) -> Result<String> {
    a.validate()?;
    ensure!(
        a.is_ready(now) && identifier(kid),
        "attempt unready or signing key missing"
    );
    let expiry = projected(a, projection, cluster_keys, now)?;
    let mut h = Header::new(Algorithm::ES256);
    h.kid = Some(kid.into());
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("gateway nonce unavailable"))?;
    let nonce = hex::encode(nonce);
    let claims = json!({
        "iss":GATEWAY,"aud":[CONNECTOR],"iat":now,"nbf":now,
        "exp":expiry.min(a.valid_until).min(now.saturating_add(MAX_LEASE)),
        "jti":nonce,"assignment":a,"requestDigest":request(a,method,body)?
    });
    Ok(encode(&h, &claims, signer)?)
}

fn binding(
    tenant: &str,
    assertion: &str,
    keys: &Value,
    method: &str,
    body: &Value,
    now: i64,
) -> Result<(Assignment, String, i64)> {
    let c = signed(assertion, keys, GATEWAY, CONNECTOR, now, MAX_LEASE)?;
    let a: Assignment = serde_json::from_value(c["assignment"].clone())?;
    a.validate()?;
    let nonce = c["jti"]
        .as_str()
        .filter(|s| s.len() == 48 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("missing request nonce")?;
    ensure!(
        a.tenant == tenant && a.is_ready(now) && c["requestDigest"] == request(&a, method, body)?,
        "invalid gateway request binding"
    );
    Ok((
        a,
        nonce.to_string(),
        c["exp"].as_i64().context("missing expiry")?,
    ))
}

/// Connector-side precheck only. This does not verify live authority,
/// consume the nonce or grant dispatch permission.
pub fn verify_binding(
    tenant: &str,
    assertion: &str,
    keys: &Value,
    method: &str,
    body: &Value,
    now: i64,
) -> Result<Assignment> {
    Ok(binding(tenant, assertion, keys, method, body, now)?.0)
}

/// Coordinator-side check. Use inside the same transaction as the claim.
/// A refreshed observation of the *same* Pod may advance revision and expiry.
pub fn verify(
    db: &Connection,
    tenant: &str,
    assertion: &str,
    keys: &Value,
    method: &str,
    body: &Value,
    now: i64,
) -> Result<Assignment> {
    let (mut signed, nonce, expiry) = binding(tenant, assertion, keys, method, body, now)?;
    let live = Queue::ready(db, tenant, &signed.attempt, now)?;
    ensure!(
        signed.revision <= live.revision && signed.observed_at <= live.observed_at,
        "future assignment"
    );
    signed.revision = live.revision;
    signed.observed_at = live.observed_at;
    signed.valid_until = live.valid_until;
    ensure!(signed == live, "inactive or foreign assignment");
    db.execute(
        "DELETE FROM gateway_nonces WHERE tenant=?1 AND expires<=?2",
        (tenant, now),
    )?;
    let accepted = db.execute(
        "INSERT OR IGNORE INTO gateway_nonces(tenant,nonce,expires) VALUES(?1,?2,?3)",
        (tenant, nonce, expiry),
    )?;
    ensure!(accepted == 1, "replayed assertion");
    Ok(live)
}
