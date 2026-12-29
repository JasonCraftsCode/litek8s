//! Process-local request binding for a trusted synthetic Job. Only the
//! protocol fixtures encode these values for a network hop.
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

// Neither type can be deserialized from an incoming request. Only this
// module can construct one, after checking a projected Kubernetes token.
pub(crate) struct Projection {
    claims: Value,
    issued: i64,
    expires: i64,
}

pub(crate) struct Binding {
    assignment: Assignment,
    digest: String,
    nonce: String,
    issued: i64,
    expires: i64,
}

#[derive(Clone, Copy)]
pub(crate) enum Handoff<'a> {
    Readiness(&'a Projection),
    Operation(&'a Binding),
}

impl Projection {
    #[cfg(test)]
    pub(crate) fn from_token(a: &Assignment, token: &str, keys: &Value, now: i64) -> Result<Self> {
        let claims = signed(token, keys, CLUSTER, AUDIENCE, now, 600)?;
        Self::verify(&a.tenant, &a.placement, &a.attempt, claims, now)
    }

    fn verify(
        tenant: &str,
        placement: &Placement,
        attempt: &str,
        c: Value,
        now: i64,
    ) -> Result<Self> {
        let k = &c["kubernetes.io"];
        let l = &c["litek8s.dev"];
        ensure!(
            label(attempt)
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
        let claims = json!({"tenant":tenant,"clusterUid":placement.cluster_uid,"namespaceUid":placement.namespace_uid,
        "sub":c["sub"],"kubernetes.io":k,"litek8s.dev":l});
        Ok(Self {
            claims,
            issued: now,
            expires: exp,
        })
    }

    pub(crate) fn ready(
        &self,
        db: &Connection,
        tenant: &str,
        attempt: &str,
        now: i64,
    ) -> Result<Option<Assignment>> {
        ensure!(
            self.issued <= now && now < self.expires,
            "expired projection"
        );
        ready(db, tenant, attempt, &self.claims, now)
    }
}

// Signed adapters are used by the cross-process protocol tests only.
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
    let claims = signed(projection, cluster_keys, CLUSTER, AUDIENCE, now, 600)?;
    let proof = Projection::verify(tenant, placement, attempt, claims, now)?;
    Handoff::Readiness(&proof).encode(signer, kid)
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
    ready(db, tenant, attempt, &c, now)
}

fn ready(
    db: &Connection,
    tenant: &str,
    attempt: &str,
    c: &Value,
    now: i64,
) -> Result<Option<Assignment>> {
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
    match_projection(&a, c)?;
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
    let proof = Binding::new(a, projection, cluster_keys, method, body, now)?;
    Handoff::Operation(&proof).encode(signer, kid)
}

impl Binding {
    fn new(
        a: &Assignment,
        projection: &str,
        cluster_keys: &Value,
        method: &str,
        body: &Value,
        now: i64,
    ) -> Result<Self> {
        a.validate()?;
        ensure!(a.is_ready(now), "attempt unready");
        let expiry = projected(a, projection, cluster_keys, now)?;
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("gateway nonce unavailable"))?;
        let nonce = hex::encode(nonce);
        Ok(Self {
            assignment: a.clone(),
            digest: request(a, method, body)?,
            nonce,
            issued: now,
            expires: expiry.min(a.valid_until).min(now.saturating_add(MAX_LEASE)),
        })
    }

    pub(crate) fn check(
        &self,
        tenant: &str,
        method: &str,
        body: &Value,
        now: i64,
    ) -> Result<&Assignment> {
        ensure!(
            self.issued <= now
                && now < self.expires
                && self.assignment.tenant == tenant
                && self.assignment.is_ready(now)
                && self.digest == request(&self.assignment, method, body)?,
            "invalid local binding"
        );
        Ok(&self.assignment)
    }

    pub(crate) fn consume(
        &self,
        db: &Connection,
        tenant: &str,
        method: &str,
        body: &Value,
        now: i64,
    ) -> Result<Assignment> {
        let assignment = self.check(tenant, method, body, now)?;
        consume(
            db,
            tenant,
            assignment.clone(),
            &self.nonce,
            self.expires,
            now,
        )
    }
}

impl Handoff<'_> {
    fn encode(self, key: &EncodingKey, kid: &str) -> Result<String> {
        ensure!(identifier(kid), "invalid signer");
        let (mut claims, audience, issued, expires) = match self {
            Self::Readiness(p) => (p.claims.clone(), READINESS, p.issued, p.expires),
            Self::Operation(b) => (
                json!({"jti":b.nonce,"assignment":b.assignment,"requestDigest":b.digest}),
                CONNECTOR,
                b.issued,
                b.expires,
            ),
        };
        claims["iss"] = json!(GATEWAY);
        claims["aud"] = json!([audience]);
        claims["iat"] = json!(issued);
        claims["nbf"] = json!(issued);
        claims["exp"] = json!(expires);
        let mut h = Header::new(Algorithm::ES256);
        h.kid = Some(kid.into());
        Ok(encode(&h, &claims, key)?)
    }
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
    let (assignment, nonce, expiry) = binding(tenant, assertion, keys, method, body, now)?;
    consume(db, tenant, assignment, &nonce, expiry, now)
}

fn consume(
    db: &Connection,
    tenant: &str,
    mut signed: Assignment,
    nonce: &str,
    expiry: i64,
    now: i64,
) -> Result<Assignment> {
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

#[cfg(test)]
mod local_tests {
    use super::*;
    use crate::runner::tests::{ready, signing_key};

    #[test]
    fn local_binding_requires_exact_input_and_live_authority() -> Result<()> {
        let db = Connection::open_in_memory()?;
        let a = ready(&db)?;
        let (cluster, keys) = signing_key("cluster")?;
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("cluster".into());
        let claims = json!({
            "iss":CLUSTER,"aud":[AUDIENCE],"iat":1000,"nbf":1000,"exp":1006,
            "sub":"system:serviceaccount:actors-jobs:agent-a",
            "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":"agent-a","uid":"sa"},
                "pod":{"name":"agent-a-123","uid":"p"}},
            "litek8s.dev":{"route":"inventory","run":"run-1","attempt":"a","jobUid":"j"}
        });
        let token = encode(&header, &claims, &cluster)?;
        let body = json!({"attempt":"a","proposal":{"quantity":3},"operationId":"op41"});
        let bind = || Binding::new(&a, &token, &keys, "POST", &body, 1003);
        let read = Projection::verify("tenant", &a.placement, "a", claims, 1003)?;
        assert_eq!(read.ready(&db, "tenant", "a", 1004)?, Some(a.clone()));
        assert!(read.ready(&db, "foreign", "a", 1004).is_err());
        assert!(read.ready(&db, "tenant", "b", 1004).is_err());
        assert!(read.ready(&db, "tenant", "a", 1006).is_err());

        let bound = bind()?;
        for (tenant, method, when) in [
            ("tenant", "GET", 1004),
            ("other", "POST", 1004),
            ("tenant", "POST", 1002),
            ("tenant", "POST", 1006),
        ] {
            assert!(bound.consume(&db, tenant, method, &body, when).is_err());
        }
        for (field, value) in [
            ("proposal", json!({"quantity":2})),
            ("operationId", json!("op42")),
            ("attempt", json!("b")),
            ("assertion", json!("injected")),
        ] {
            let mut changed = body.clone();
            changed[field] = value;
            assert!(
                bound
                    .consume(&db, "tenant", "POST", &changed, 1004)
                    .is_err()
            );
        }
        let consume = |b: &Binding| b.consume(&db, "tenant", "POST", &body, 1004);
        assert_eq!(consume(&bound)?, a);
        assert!(consume(&bound).is_err());
        let pending = bind()?;
        Queue::cancel(&db, "tenant", "run-1")?;
        assert!(consume(&pending).is_err());
        Ok(())
    }
}
